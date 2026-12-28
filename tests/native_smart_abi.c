/* Compile against the distribution's real headers, not copied Rust declarations. */
#include <stdint.h>
#include <stddef.h>
#include <sys/ioctl.h>
#include <linux/nvme_ioctl.h>
#include <scsi/sg.h>

_Static_assert(sizeof(struct nvme_admin_cmd) == 72, "NVMe ioctl layout changed");
_Static_assert(offsetof(struct nvme_admin_cmd, addr) == 24, "NVMe buffer address offset");
_Static_assert(offsetof(struct nvme_admin_cmd, timeout_ms) == 64, "NVMe timeout offset");
_Static_assert(NVME_IOCTL_ADMIN_CMD == 0xc0484e41UL, "NVMe ioctl request changed");
#if UINTPTR_MAX == UINT64_MAX
_Static_assert(sizeof(sg_io_hdr_t) == 88, "SG_IO layout changed");
_Static_assert(offsetof(sg_io_hdr_t, usr_ptr) == 56, "SG_IO user pointer offset");
_Static_assert(offsetof(sg_io_hdr_t, status) == 64, "SG_IO status offset");
#endif
_Static_assert(SG_IO == 0x2285, "SG_IO request changed");

int main(void) {
    return 0;
}
