#include <switch/services/bsd.h>

int roblox_bsd_errno(void) {
    return g_bsdErrno;
}

unsigned int roblox_bsd_result(void) {
    return (unsigned int)g_bsdResult;
}