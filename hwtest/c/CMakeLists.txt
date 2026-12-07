# rp-unprobe's hardware tests in C and C++: built and run by `cargo xtask hw-test` (see
# ../README.md), not by hand. The same scenarios and the same size program as ../rust.

cmake_minimum_required(VERSION 3.13)

include(../../examples/pico_sdk_import.cmake)
project(hwtest C CXX ASM)
pico_sdk_init()

add_subdirectory(../../c-port unprobe)

# The scenarios: one firmware per language (the xtask patches the scenario in before
# flashing), and the same with FORCE_ENABLE (on in a release build too).
foreach (lang c cpp)
    foreach (variant "" "_forced")
        set(target hwtest_${lang}${variant})
        add_executable(${target} main.${lang})
        target_link_libraries(${target} pico_stdlib pico_multicore)
        if (variant STREQUAL "_forced")
            unprobe_enable(${target} FORCE_ENABLE NO_RUN_TARGET)
        else()
            unprobe_enable(${target} NO_RUN_TARGET)
        endif()
    endforeach()
endforeach()
target_compile_features(hwtest_cpp PRIVATE cxx_std_17)
target_compile_features(hwtest_cpp_forced PRIVATE cxx_std_17)

# The size program without rp-unprobe (`none`), with each feature, and with all of them and
# FORCE_ENABLE (`forced`: on in a release build too).
function(size_variant lang name)
    set(target size_${lang}_${name})
    add_executable(${target} size.${lang})
    target_link_libraries(${target} pico_stdlib)
    if (lang STREQUAL "cpp")
        target_compile_features(${target} PRIVATE cxx_std_17)
    endif()
    if (NOT name STREQUAL "none")
        target_compile_definitions(${target} PRIVATE WITH_UNPROBE=1)
        unprobe_enable(${target} NO_RUN_TARGET ${ARGN})
    endif()
endfunction()

foreach (lang c cpp)
    size_variant(${lang} none)
    size_variant(${lang} logger NO_PANIC_HANDLER NO_HARDFAULT_HANDLER NO_BOOTSEL_TOUCH)
    size_variant(${lang} panic NO_HARDFAULT_HANDLER NO_BOOTSEL_TOUCH)
    size_variant(${lang} hardfault NO_BOOTSEL_TOUCH)
    size_variant(${lang} full)
    size_variant(${lang} forced FORCE_ENABLE)
endforeach()
