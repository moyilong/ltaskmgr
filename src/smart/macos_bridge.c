/* Use SDK-declared COM interfaces; never guess a private vtable or user-client
 * selector. */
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
#if __has_include(<IOKit/storage/nvme/NVMeSMARTLib.h>)
#include <IOKit/storage/nvme/NVMeSMARTLib.h>
#define HAVE_NVME_SMART 1
#endif

typedef struct {
  char path[128], model[256], serial[128], firmware[64];
  int32_t kind, identify_ok, data_ok, threshold_ok, status;
  char error[256];
  uint8_t identify[512], data[512], thresholds[512];
} SmartRecord;
_Static_assert(sizeof(SmartRecord) == 2388, "Rust/C SMART record size");
_Static_assert(offsetof(SmartRecord, identify) == 852, "Rust/C IDENTIFY offset");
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
  if (result != kIOReturnSuccess || !plugin)
    return 0;
  HRESULT hr = (*plugin)->QueryInterface(
      plugin, CFUUIDGetUUIDBytes(kIOATASMARTInterfaceID), (LPVOID *)&smart);
  IODestroyPlugInInterface(plugin);
  if (hr || !smart)
    return 0;
  record->kind = 1;
  _Alignas(8) uint8_t data[512] = {0};
  UInt32 size = sizeof(data);
  if ((*smart)->SMARTGetATAIdentifyData(smart, (void *)data, size, &size) ==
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
  if ((*smart)->SMARTGetSMARTStatus(smart, &exceeded) == kIOReturnSuccess)
    record->status = exceeded ? 0 : 1;
  (*smart)->Release(smart);
  return 1;
#else
  (void)service;
  (void)record;
  return 0;
#endif
}

static int read_nvme(io_service_t service, SmartRecord *record) {
#ifdef HAVE_NVME_SMART
  IOCFPlugInInterface **plugin = NULL;
  IONVMeSMARTInterface **smart = NULL;
  SInt32 score = 0;
  IOReturn result = IOCreatePlugInInterfaceForService(
      service, kIONVMeSMARTUserClientTypeID, kIOCFPlugInInterfaceID, &plugin,
      &score);
  if (result != kIOReturnSuccess || !plugin)
    return 0;
  HRESULT hr = (*plugin)->QueryInterface(
      plugin, CFUUIDGetUUIDBytes(kIONVMeSMARTInterfaceID), (LPVOID *)&smart);
  IODestroyPlugInInterface(plugin);
  if (hr || !smart)
    return 0;
  record->kind = 2;
  _Alignas(8) uint8_t data[512] = {0};
  result = (*smart)->SMARTReadData(smart, (void *)data);
  if (result == kIOReturnSuccess) {
    memcpy(record->data, data, sizeof(data));
    record->data_ok = 1;
  } else
    snprintf(record->error, sizeof(record->error),
             "IOKit NVMe SMART read failed (0x%08x)", (unsigned)result);
  (*smart)->Release(smart);
  return 1;
#else
  (void)service;
  (void)record;
  return 0;
#endif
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
    io_registry_entry_t provider = 0;
    for (unsigned depth = 0; depth < 64; depth++) {
      if (property_true(entry, CFSTR("SMART Capable")) ||
          IOObjectConformsTo(entry, "IOBlockStorageDevice")) {
        provider = entry;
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
    if (provider) {
      uint64_t registry_id = 0;
      IOReturn id_result =
          IORegistryEntryGetRegistryEntryID(provider, &registry_id);
      CFNumberRef key = id_result == kIOReturnSuccess
                            ? CFNumberCreate(kCFAllocatorDefault,
                                             kCFNumberSInt64Type, &registry_id)
                            : NULL;
      int duplicate = key && CFSetContainsValue(seen, key);
      if (key) {
        CFSetAddValue(seen, key);
        CFRelease(key);
      }
      if (!duplicate) {
        characteristics(provider, &record);
        io_name_t class_name = {0};
        IOObjectGetClass(provider, class_name);
        if (strstr(class_name, "NVMe"))
          record.kind = 2;
        int opened = record.kind == 2 ? read_nvme(provider, &record)
                                      : read_ata(provider, &record);
        if (!opened && record.kind != 2)
          opened = read_nvme(provider, &record);
        if (!opened) {
          snprintf(record.error, sizeof(record.error),
                   "IOKit/SDK does not export a readable SMART interface for "
                   "this device");
        }
        callback(&record, context);
      }
    }
    if (entry)
      IOObjectRelease(entry);
    IOObjectRelease(media);
  }
  CFRelease(seen);
  IOObjectRelease(iterator);
  return 0;
}
