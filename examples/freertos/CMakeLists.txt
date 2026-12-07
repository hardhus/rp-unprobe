# rp-unprobe example with FreeRTOS: logging from tasks, and crashes inside tasks (a task
# stack overflow is caught by the RP2350's per-task stack limit, PSPLIM).
#
#   cmake --preset pico2_w        (or pico_w, pico2, pico)
#   cmake --build --preset pico2_w --target run
#
# Try a crash: cmake --preset pico2_w -DCRASH=1 (1..3, see main.c)
#
# FreeRTOS comes from FREERTOS_KERNEL_PATH (CMake or environment), or is downloaded
# (Raspberry Pi's FreeRTOS-Kernel, which has the RP2040 and RP2350 ports).

cmake_minimum_required(VERSION 3.14)

if (NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE Debug CACHE STRING "Build type" FORCE)
endif()

include(../pico_sdk_import.cmake)
project(freertos C CXX ASM)
pico_sdk_init()

if (NOT FREERTOS_KERNEL_PATH AND DEFINED ENV{FREERTOS_KERNEL_PATH})
    set(FREERTOS_KERNEL_PATH $ENV{FREERTOS_KERNEL_PATH})
endif()
if (NOT FREERTOS_KERNEL_PATH)
    include(FetchContent)
    FetchContent_Declare(freertos_kernel
        GIT_REPOSITORY https://github.com/raspberrypi/FreeRTOS-Kernel.git
        GIT_TAG 4f7299d6ea746b27a9dd19e87af568e34bd65b15
        # Only the sources: the port's import file below sets up the targets.
        SOURCE_SUBDIR do-not-add)
    FetchContent_MakeAvailable(freertos_kernel)
    set(FREERTOS_KERNEL_PATH ${freertos_kernel_SOURCE_DIR})
endif()
# Despite its folder, this file picks the port by PICO_PLATFORM: RP2040 for pico and pico_w.
include(${FREERTOS_KERNEL_PATH}/portable/ThirdParty/GCC/RP2350_ARM_NTZ/FreeRTOS_Kernel_import.cmake)

add_subdirectory(../../c-port unprobe)

add_executable(freertos main.c)
# FreeRTOSConfig.h is in this directory
target_include_directories(freertos PRIVATE ${CMAKE_CURRENT_LIST_DIR})
target_link_libraries(freertos pico_stdlib FreeRTOS-Kernel-Heap4)
if (DEFINED CRASH)
    target_compile_definitions(freertos PRIVATE CRASH=${CRASH})
endif()

unprobe_enable(freertos PRODUCT "${PICO_BOARD} FreeRTOS" FORMAT detailed)
