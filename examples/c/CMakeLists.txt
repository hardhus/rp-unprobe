# rp-unprobe example in C: blinks the LED, logs, and crashes on request.
#
#   cmake --preset pico2_w        (or pico_w, pico2, pico; *-release for a build without unprobe)
#   cmake --build --preset pico2_w --target run
#
# Try a crash: cmake --preset pico2_w -DCRASH=4 (1..8, see main.c)

cmake_minimum_required(VERSION 3.13)

# The SDK builds Release when no build type is given; unprobe is on in Debug builds.
# (The presets set Debug already; this is for a plain `cmake -B build`.)
if (NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE Debug CACHE STRING "Build type" FORCE)
endif()

include(../pico_sdk_import.cmake)
project(blinky C CXX ASM)
pico_sdk_init()

# In your own project, get rp-unprobe with FetchContent instead:
#   include(FetchContent)
#   FetchContent_Declare(unprobe GIT_REPOSITORY https://github.com/hardhus/rp-unprobe
#                        GIT_TAG v0.3.0 SOURCE_SUBDIR c-port)
#   FetchContent_MakeAvailable(unprobe)
add_subdirectory(../../c-port unprobe)

add_executable(blinky main.c)
target_link_libraries(blinky pico_stdlib)
if (PICO_CYW43_SUPPORTED)
    # The LED of the Pico W / Pico 2 W is on the WiFi chip.
    target_link_libraries(blinky pico_cyw43_arch_none)
endif()
if (DEFINED CRASH)
    target_compile_definitions(blinky PRIVATE CRASH=${CRASH})
endif()

unprobe_enable(blinky PRODUCT "${PICO_BOARD} blinky (C)")
