/* A stand-in for the Pico SDK's pico.h, for the C++ formatter's tests on the computer (see
 * ../format.cpp): only what unprobe.h uses. */
#ifndef HOST_PICO_H
#define HOST_PICO_H

#ifdef __cplusplus
extern "C" {
#endif
__attribute__((noreturn, format(printf, 1, 2))) void panic(const char *fmt, ...);
#ifdef __cplusplus
}
#endif

#endif
