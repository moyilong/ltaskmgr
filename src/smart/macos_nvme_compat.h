#ifndef LTASKMGR_MACOS_NVME_COMPAT_H
#define LTASKMGR_MACOS_NVME_COMPAT_H

#include <CoreFoundation/CFPlugInCOM.h>
#include <IOKit/IOKitLib.h>
#include <stddef.h>

#if !defined(LTASKMGR_FORCE_NVME_COMPAT) &&                                    \
    __has_include(<IOKit/storage/nvme/NVMeSMARTLibExternal.h>)
#include <IOKit/storage/nvme/NVMeSMARTLibExternal.h>
#elif !defined(LTASKMGR_FORCE_NVME_COMPAT) &&                                  \
    __has_include(<IOKit/storage/nvme/NVMeSMARTLib.h>)
#include <IOKit/storage/nvme/NVMeSMARTLib.h>
#else
/* Compatibility declarations supplied from smartmontools' os_darwin.h,
 * based on NVMeSMARTLibExternal.h. No smartmontools implementation is linked.
 * https://github.com/smartmontools/smartmontools/blob/master/smartmontools/os_darwin.h
 * Keep the reserved slots: they are part of the plugin ABI. */
#define kIONVMeSMARTUserClientTypeID                                           \
  CFUUIDGetConstantUUIDWithBytes(NULL, 0xAA, 0x0F, 0xA6, 0xF9, 0xC2, 0xD6,     \
                                 0x45, 0x7F, 0xB1, 0x0B, 0x59, 0xA1, 0x32,     \
                                 0x53, 0x29, 0x2F)
#define kIONVMeSMARTInterfaceID                                                \
  CFUUIDGetConstantUUIDWithBytes(NULL, 0xCC, 0xD1, 0xDB, 0x19, 0xFD, 0x9A,     \
                                 0x4D, 0xAF, 0xBF, 0x95, 0x12, 0x45, 0x4B,     \
                                 0x23, 0x0A, 0xB6)

struct nvme_smart_log;
struct nvme_id_ctrl;
typedef struct IONVMeSMARTInterface {
  IUNKNOWN_C_GUTS;
  UInt16 version;
  UInt16 revision;
  IOReturn (*SMARTReadData)(void *interface, struct nvme_smart_log *data);
  IOReturn (*GetIdentifyData)(void *interface, struct nvme_id_ctrl *data,
                              unsigned int ns);
  UInt64 reserved0;
  UInt64 reserved1;
  /* numDWords is zero based. */
  IOReturn (*GetLogPage)(void *interface, void *data, unsigned int logPageId,
                         unsigned int numDWords);
  UInt64 reserved2;
  UInt64 reserved3;
  UInt64 reserved4;
  UInt64 reserved5;
  UInt64 reserved6;
  UInt64 reserved7;
  UInt64 reserved8;
  UInt64 reserved9;
  UInt64 reserved10;
  UInt64 reserved11;
  UInt64 reserved12;
  UInt64 reserved13;
  UInt64 reserved14;
  UInt64 reserved15;
  UInt64 reserved16;
  UInt64 reserved17;
  UInt64 reserved18;
  UInt64 reserved19;
} IONVMeSMARTInterface;

_Static_assert(sizeof(IONVMeSMARTInterface) == 224,
               "NVMe compatibility interface size");
_Static_assert(offsetof(IONVMeSMARTInterface, GetLogPage) == 72,
               "NVMe compatibility log-page slot");
#endif

/* Both supported macOS targets are 64-bit. Check the SDK declaration too,
 * when available, so an incompatible ABI cannot silently compile. */
_Static_assert(sizeof(void *) == 8,
               "NVMe SMART requires a 64-bit macOS target");
_Static_assert(offsetof(IONVMeSMARTInterface, version) == 32,
               "NVMe COM prefix layout");
_Static_assert(offsetof(IONVMeSMARTInterface, SMARTReadData) == 40,
               "NVMe SMART read slot");
_Static_assert(offsetof(IONVMeSMARTInterface, GetIdentifyData) == 48,
               "NVMe identify slot");

#endif
