/* Use SDK interfaces, with a verified NVMe compatibility declaration when
 * the SDK does not ship the NVMe SMART header. */
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOCFPlugIn.h>
#include <IOKit/IOKitLib.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#if __has_include(<IOKit/storage/ata/ATASMARTLib.h>)
#include <IOKit/storage/ata/ATASMARTLib.h>
#define HAVE_ATA_SMART 1
#endif
#include "macos_nvme_compat.h"

typedef struct {
  char path[128], model[256], serial[128], firmware[64];
  int32_t kind, identify_ok, data_ok, threshold_ok, status;
  char error[256];
  uint8_t identify[512], data[512], thresholds[512];
} SmartRecord;
_Static_assert(sizeof(SmartRecord) == 2388, "Rust/C SMART record size");
_Static_assert(offsetof(SmartRecord, identify) == 852,
               "Rust/C IDENTIFY offset");
_Static_assert(offsetof(SmartRecord, data) == 1364, "Rust/C SMART data offset");
typedef void (*record_callback)(const SmartRecord *, void *);
typedef int32_t (*stop_callback)(void *);

static void property_text(io_registry_entry_t entry, CFStringRef key, char *out,
                          size_t size) {
  CFTypeRef property =
      IORegistryEntryCreateCFProperty(entry, key, kCFAllocatorDefault, 0);
  if (!property)
    return;
  if (CFGetTypeID(property) == CFStringGetTypeID())
    CFStringGetCString(property, out, (CFIndex)size, kCFStringEncodingUTF8);
  CFRelease(property);
}
static int property_true(io_registry_entry_t entry, CFStringRef key) {
  CFTypeRef property =
      IORegistryEntryCreateCFProperty(entry, key, kCFAllocatorDefault, 0);
  int value = property && CFGetTypeID(property) == CFBooleanGetTypeID() &&
              CFBooleanGetValue((CFBooleanRef)property);
  if (property)
    CFRelease(property);
  return value;
}
static void characteristics(io_registry_entry_t entry, SmartRecord *r) {
  CFTypeRef property = IORegistryEntryCreateCFProperty(
      entry, CFSTR("Device Characteristics"), kCFAllocatorDefault, 0);
  if (property && CFGetTypeID(property) == CFDictionaryGetTypeID()) {
    const CFStringRef keys[] = {CFSTR("Product Name"), CFSTR("Serial Number"),
                                CFSTR("Product Revision Level")};
    char *outputs[] = {r->model, r->serial, r->firmware};
    size_t sizes[] = {sizeof(r->model), sizeof(r->serial), sizeof(r->firmware)};
    for (unsigned i = 0; i < 3; i++) {
      CFTypeRef v = CFDictionaryGetValue((CFDictionaryRef)property, keys[i]);
      if (v && CFGetTypeID(v) == CFStringGetTypeID())
        CFStringGetCString(v, outputs[i], (CFIndex)sizes[i],
                           kCFStringEncodingUTF8);
    }
  }
  if (property)
    CFRelease(property);
}

static int read_ata(io_service_t service, SmartRecord *record) {
#ifdef HAVE_ATA_SMART
  IOCFPlugInInterface **plugin = NULL;
  IOATASMARTInterface **smart = NULL;
  SInt32 score = 0;
  IOReturn result = IOCreatePlugInInterfaceForService(
      service, kIOATASMARTUserClientTypeID, kIOCFPlugInInterfaceID, &plugin,
      &score);
  if (result != kIOReturnSuccess || !plugin) {
    snprintf(record->error, sizeof(record->error),
             "IOKit ATA CreatePlugIn failed (0x%08x)%s", (unsigned)result,
             result == kIOReturnNotPrivileged ? ": permission denied" : "");
    if (plugin)
      IODestroyPlugInInterface(plugin);
    return 0;
  }
  HRESULT hr = (*plugin)->QueryInterface(
      plugin, CFUUIDGetUUIDBytes(kIOATASMARTInterfaceID), (LPVOID *)&smart);
  if (hr || !smart) {
    snprintf(record->error, sizeof(record->error),
             "IOKit ATA QueryInterface failed (0x%08x)", (unsigned)hr);
    if (smart)
      (*smart)->Release(smart);
    IODestroyPlugInInterface(plugin);
    return 0;
  }
  /* IODestroyPlugInInterface stops the plugin/user client. Keep it alive
   * until every SMART call and the SMART interface release have completed. */
  record->error[0] = 0;
  record->kind = 1;
  _Alignas(8) uint8_t data[512] = {0};
  UInt32 size = sizeof(data);
  if ((*smart)->GetATAIdentifyData(smart, (void *)data, size, &size) ==
          kIOReturnSuccess &&
      size == sizeof(data)) {
    memcpy(record->identify, data, sizeof(data));
    record->identify_ok = 1;
  }
  memset(data, 0, sizeof(data));
  result = (*smart)->SMARTReadData(smart, (void *)data);
  if (result == kIOReturnSuccess) {
    memcpy(record->data, data, sizeof(data));
    record->data_ok = 1;
  } else
    snprintf(record->error, sizeof(record->error),
             "IOKit ATA SMART read failed (0x%08x)", (unsigned)result);
  memset(data, 0, sizeof(data));
  if ((*smart)->SMARTReadDataThresholds(smart, (void *)data) ==
      kIOReturnSuccess) {
    memcpy(record->thresholds, data, sizeof(data));
    record->threshold_ok = 1;
  }
  Boolean exceeded = 0;
  if ((*smart)->SMARTReturnStatus(smart, &exceeded) == kIOReturnSuccess)
    record->status = exceeded ? 0 : 1;
  (*smart)->Release(smart);
  IODestroyPlugInInterface(plugin);
  return 1;
#else
  (void)service;
  snprintf(record->error, sizeof(record->error),
           "ATA SMART backend unavailable: build SDK lacks ATASMARTLib.h");
  return 0;
#endif
}

static int read_nvme(io_service_t service, SmartRecord *record) {
  IOCFPlugInInterface **plugin = NULL;
  IONVMeSMARTInterface **smart = NULL;
  SInt32 score = 0;
  IOReturn result = IOCreatePlugInInterfaceForService(
      service, kIONVMeSMARTUserClientTypeID, kIOCFPlugInInterfaceID, &plugin,
      &score);
  if (result != kIOReturnSuccess || !plugin) {
    snprintf(record->error, sizeof(record->error),
             "IOKit NVMe CreatePlugIn failed (0x%08x)%s", (unsigned)result,
             result == kIOReturnNotPrivileged ? ": permission denied" : "");
    if (plugin)
      IODestroyPlugInInterface(plugin);
    return 0;
  }
  HRESULT hr = (*plugin)->QueryInterface(
      plugin, CFUUIDGetUUIDBytes(kIONVMeSMARTInterfaceID), (LPVOID *)&smart);
  if (hr || !smart) {
    snprintf(record->error, sizeof(record->error),
             "IOKit NVMe QueryInterface failed (0x%08x)", (unsigned)hr);
    if (smart)
      (*smart)->Release(smart);
    IODestroyPlugInInterface(plugin);
    return 0;
  }
  /* QueryInterface retains the COM object, but does not protect its Mach
   * connection from an explicit plugin Stop via IODestroyPlugInInterface. */
  record->error[0] = 0;
  record->kind = 2;
  if (!(*smart)->SMARTReadData) {
    snprintf(record->error, sizeof(record->error),
             "IOKit NVMe interface has no SMARTReadData method");
    (*smart)->Release(smart);
    IODestroyPlugInInterface(plugin);
    return 1;
  }
  _Alignas(8) uint8_t data[512] = {0};
  result = (*smart)->SMARTReadData(smart, (void *)data);
  if (result == kIOReturnSuccess) {
    memcpy(record->data, data, sizeof(data));
    record->data_ok = 1;
  } else
    snprintf(record->error, sizeof(record->error),
             "IOKit NVMe SMART read failed (0x%08x)", (unsigned)result);
  (*smart)->Release(smart);
  IODestroyPlugInInterface(plugin);
  return 1;
}

/* Query every plausible ancestor: a namespace/block device may not itself
 * expose the SMART plugin, whereas its controller does. */
static int read_candidate(io_registry_entry_t entry, SmartRecord *record,
                          int nvme) {
  if (nvme) {
    record->kind = 2;
    return read_nvme(entry, record);
  }
  if (read_ata(entry, record))
    return 1;
  char ata_error[sizeof(record->error)];
  memcpy(ata_error, record->error, sizeof(ata_error));
  if (read_nvme(entry, record))
    return 1;
  char nvme_error[sizeof(record->error)];
  memcpy(nvme_error, record->error, sizeof(nvme_error));
  snprintf(record->error, sizeof(record->error), "%.120s; %.120s", ata_error,
           nvme_error);
  return 0;
}

int32_t ltaskmgr_macos_smart_read(record_callback callback,
                                  stop_callback stopped, void *context) {
  io_iterator_t iterator = 0;
  IOReturn result =
      IOServiceGetMatchingServices(0, IOServiceMatching("IOMedia"), &iterator);
  if (result != kIOReturnSuccess)
    return result;
  CFMutableSetRef seen =
      CFSetCreateMutable(kCFAllocatorDefault, 0, &kCFTypeSetCallBacks);
  if (!seen) {
    IOObjectRelease(iterator);
    return kIOReturnNoMemory;
  }
  io_service_t media;
  while ((media = IOIteratorNext(iterator))) {
    if (stopped(context)) {
      IOObjectRelease(media);
      break;
    }
    if (!property_true(media, CFSTR("Whole"))) {
      IOObjectRelease(media);
      continue;
    }
    SmartRecord record = {0};
    record.status = -1;
    char bsd[96] = {0};
    property_text(media, CFSTR("BSD Name"), bsd, sizeof(bsd));
    snprintf(record.path, sizeof(record.path), "/dev/%s", bsd);
    io_registry_entry_t entry = media;
    IOObjectRetain(entry);
    uint64_t selected_id = 0;
    int best_score = 0;
    int duplicate = 0;
    for (unsigned depth = 0; depth < 64; depth++) {
      if (stopped(context))
        break;
      io_name_t class_name = {0};
      IOObjectGetClass(entry, class_name);
      int nvme = property_true(entry, CFSTR("NVMe SMART Capable")) ||
                 strstr(class_name, "NVMe") != NULL ||
                 IOObjectConformsTo(entry, "IONVMeController");
      if (nvme || property_true(entry, CFSTR("SMART Capable")) ||
          IOObjectConformsTo(entry, "IOBlockStorageDevice")) {
        uint64_t registry_id = 0;
        int has_id = IORegistryEntryGetRegistryEntryID(entry, &registry_id) ==
                     kIOReturnSuccess;
        CFNumberRef key =
            has_id ? CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt64Type,
                                    &registry_id)
                   : NULL;
        duplicate = key && CFSetContainsValue(seen, key);
        if (key)
          CFRelease(key);
        if (duplicate)
          break;

        SmartRecord candidate = {0};
        candidate.status = -1;
        memcpy(candidate.path, record.path, sizeof(candidate.path));
        memcpy(candidate.model, record.model, sizeof(candidate.model));
        memcpy(candidate.serial, record.serial, sizeof(candidate.serial));
        memcpy(candidate.firmware, record.firmware, sizeof(candidate.firmware));
        characteristics(entry, &candidate);
        int opened = read_candidate(entry, &candidate, nvme);
        int score = candidate.data_ok ? 4 : opened ? 3 : nvme ? 2 : 1;
        if (score > best_score) {
          record = candidate;
          selected_id = has_id ? registry_id : 0;
          best_score = score;
        }
        if (candidate.data_ok)
          break;
      }
      io_registry_entry_t parent = 0;
      result = IORegistryEntryGetParentEntry(entry, kIOServicePlane, &parent);
      IOObjectRelease(entry);
      entry = 0;
      if (result != kIOReturnSuccess)
        break;
      entry = parent;
    }
    if (best_score && !duplicate && !stopped(context)) {
      CFNumberRef key = selected_id
                            ? CFNumberCreate(kCFAllocatorDefault,
                                             kCFNumberSInt64Type, &selected_id)
                            : NULL;
      if (key) {
        CFSetAddValue(seen, key);
        CFRelease(key);
      }
      callback(&record, context);
    }
    if (entry)
      IOObjectRelease(entry);
    IOObjectRelease(media);
  }
  CFRelease(seen);
  IOObjectRelease(iterator);
  return 0;
}
