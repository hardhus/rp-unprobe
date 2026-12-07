# rp-unprobe example in C++: the same blinky, with unprobe.hpp ({} formatting).
#
#   cmake --preset pico2_w        (or pico_w, pico2, pico; *-release for a build without unprobe)
#   cmake --build --preset pico2_w --target run
#
# Try a crash: cmake --preset pico2_w -DCRASH=3 (1..4, see main.cpp)

cmake_minimum_required(VERSION 3.13)

if (NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE Debug CACHE STRING "Build type" FORCE)
endif()

include(../pico_sdk_import.cmake)
project(blinky_cpp C CXX ASM)
pico_sdk_init()

add_subdirectory(../../c-port unprobe)

add_executable(blinky_cpp main.cpp)
# unprobe.hpp needs C++17; the Pico SDK selects C++11 (setting CMAKE_CXX_STANDARD before
# pico_sdk_init() doesn't help: it overwrites it).
target_compile_features(blinky_cpp PRIVATE cxx_std_17)
target_link_libraries(blinky_cpp pico_stdlib)
if (PICO_CYW43_SUPPORTED)
    target_link_libraries(blinky_cpp pico_cyw43_arch_none)
endif()
if (DEFINED CRASH)
    target_compile_definitions(blinky_cpp PRIVATE CRASH=${CRASH})
endif()

unprobe_enable(blinky_cpp PRODUCT "${PICO_BOARD} blinky (C++)" FORMAT detailed)
