/* Exercise the production reader against a plugin that invalidates its
 * connection on destroy. This test needs the real SDK, but no physical disk. */
#define LTASKMGR_FORCE_NVME_COMPAT
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOCFPlugIn.h>
#include <IOKit/IOKitLib.h>
#include <assert.h>
#include <string.h>

static __typeof__(IOCreatePlugInInterfaceForService) fake_create;
static __typeof__(IODestroyPlugInInterface) fake_destroy;
#define IOCreatePlugInInterfaceForService fake_create
#define IODestroyPlugInInterface fake_destroy
#include "../src/smart/macos_bridge.c"
#undef IOCreatePlugInInterfaceForService
#undef IODestroyPlugInInterface

static int connected, releases, destroys, reads, query_failed, read_failed;
static IONVMeSMARTInterface smart_table;
static IONVMeSMARTInterface *smart = &smart_table;

static ULONG fake_release(void *interface) {
  assert(interface == &smart);
  assert(connected);
  assert(releases++ == 0);
  return 1;
}

static IOReturn fake_read(void *interface, struct nvme_smart_log *data) {
  assert(interface == &smart);
  /* The previous bug called IODestroyPlugInInterface before reaching here. */
  assert(connected);
  assert(releases == 0);
  reads++;
  if (read_failed)
    return kIOReturnError;
  memset(data, 0, 512);
  ((unsigned char *)data)[3] = 100;
  return kIOReturnSuccess;
}

static HRESULT fake_query(void *interface, REFIID iid, LPVOID *out) {
  (void)interface;
  (void)iid;
  assert(connected);
  if (query_failed) {
    *out = NULL;
    return (HRESULT)-1;
  }
  *out = &smart;
  return 0;
}

static IOCFPlugInInterface plugin_table = {.QueryInterface = fake_query};
static IOCFPlugInInterface *plugin = &plugin_table;

static IOReturn fake_create(io_service_t service, CFUUIDRef plugin_type,
                            CFUUIDRef interface_type,
                            IOCFPlugInInterface ***out, SInt32 *score) {
  (void)service;
  (void)plugin_type;
  (void)interface_type;
  connected = 1;
  *out = &plugin;
  *score = 0;
  return kIOReturnSuccess;
}

static IOReturn fake_destroy(IOCFPlugInInterface **interface) {
  assert(interface == &plugin);
  assert(connected);
  assert(destroys++ == 0);
  assert(releases == (query_failed ? 0 : 1));
  connected = 0;
  return kIOReturnSuccess;
}

int main(void) {
  /* Success, failed SMART read, absent method and failed QueryInterface. */
  for (int scenario = 0; scenario < 4; scenario++) {
    connected = releases = destroys = reads = 0;
    query_failed = scenario == 3;
    read_failed = scenario == 1;
    smart_table = (IONVMeSMARTInterface){
        .Release = fake_release,
        .SMARTReadData = scenario == 2 ? NULL : fake_read,
    };
    SmartRecord record = {0};
    int opened = read_nvme(0, &record);
    assert(opened == !query_failed);
    assert(record.data_ok == (scenario == 0));
    assert(reads == (scenario < 2 ? 1 : 0));
    assert(destroys == 1);
    assert(releases == (query_failed ? 0 : 1));
    assert(!connected);
    if (scenario != 0)
      assert(record.error[0] != 0);
  }
  return 0;
}
