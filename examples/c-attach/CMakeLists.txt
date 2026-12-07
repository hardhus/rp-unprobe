# rp-unprobe example: your own USB device (here two serial ports) with the unprobe log port
# added to it, like `unprobe::attach!` in Rust.
#
#   cmake --preset pico2_w
#   cmake --build --preset pico2_w --target run
#
# The board shows up as one composite device with two serial ports: the first is the log
# (the CLI picks the lowest interface), the second echoes back what you type.

cmake_minimum_required(VERSION 3.13)

if (NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE Debug CACHE STRING "Build type" FORCE)
endif()

include(../pico_sdk_import.cmake)
project(attach C CXX ASM)
pico_sdk_init()

add_subdirectory(../../c-port unprobe)

add_executable(attach main.c usb_descriptors.c)
# tusb_config.h is in this directory
target_include_directories(attach PRIVATE ${CMAKE_CURRENT_LIST_DIR})
target_link_libraries(attach pico_stdlib pico_unique_id tinyusb_device)

# VID/PID: our own device's, so `unprobe run` finds it.
unprobe_enable(attach ATTACH VID 0xc0de PID 0xca7e)
