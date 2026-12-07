# rp-unprobe for the Raspberry Pi Pico SDK.
#
# Include it after pico_sdk_init(), then enable it for your executable:
#
#   include(FetchContent)
#   FetchContent_Declare(unprobe
#       GIT_REPOSITORY https://github.com/hardhus/rp-unprobe
#       GIT_TAG v0.3.0
#       SOURCE_SUBDIR c-port)
#   FetchContent_MakeAvailable(unprobe)
#
#   add_executable(app main.c)
#   target_link_libraries(app pico_stdlib)
#   unprobe_enable(app)
#
# `cmake --build build --target run` then flashes the board (no BOOTSEL button needed after
# the first time) and streams the log into the terminal.
#
# Like the Rust crate, it is on in Debug builds and gone in the others (Release, MinSizeRel,
# RelWithDebInfo): the macros are empty and nothing of unprobe is compiled or linked.
# To keep it in an optimized build: -DUNPROBE_FORCE_ENABLE=ON, or unprobe_enable(app FORCE_ENABLE).

cmake_minimum_required(VERSION 3.13)

if (NOT COMMAND pico_add_library)
    message(FATAL_ERROR "rp-unprobe: add it after pico_sdk_init() (it needs the Pico SDK)")
endif()

if (TARGET unprobe)
    return()
endif()

set(UNPROBE_VERSION 0.3.0 CACHE INTERNAL "rp-unprobe version")
set(UNPROBE_DIR ${CMAKE_CURRENT_LIST_DIR} CACHE INTERNAL "rp-unprobe C library directory")

option(UNPROBE_FORCE_ENABLE "rp-unprobe: also on in optimized builds (Release, MinSizeRel, RelWithDebInfo), not only Debug" OFF)

# Only the header: what a target gets with unprobe off (the macros are empty).
# unprobe_reboot_to_bootsel() is the boot ROM's call then.
add_library(unprobe_headers INTERFACE)
target_include_directories(unprobe_headers INTERFACE ${CMAKE_CURRENT_LIST_DIR}/include)
target_link_libraries(unprobe_headers INTERFACE pico_bootrom)

# Everything: what a target gets with unprobe on.
add_library(unprobe INTERFACE)
target_link_libraries(unprobe INTERFACE unprobe_headers)
target_sources(unprobe INTERFACE
        ${CMAKE_CURRENT_LIST_DIR}/src/fault.c
        ${CMAKE_CURRENT_LIST_DIR}/src/init.c
        ${CMAKE_CURRENT_LIST_DIR}/src/log.c
        ${CMAKE_CURRENT_LIST_DIR}/src/panic.c
        ${CMAKE_CURRENT_LIST_DIR}/src/stack.c
        ${CMAKE_CURRENT_LIST_DIR}/src/usb.c
)
# unprobe's tusb_config.h for TinyUSB (not with ATTACH: then it is the application's)
add_library(unprobe_tusb_config INTERFACE)
target_include_directories(unprobe_tusb_config INTERFACE ${CMAKE_CURRENT_LIST_DIR}/src/tusb)
target_link_libraries(unprobe INTERFACE
    hardware_irq
    hardware_sync
    pico_bootrom
    pico_printf
    pico_runtime
    pico_stdio
    pico_sync
    pico_time
    pico_unique_id
    tinyusb_device
)

include(${CMAKE_CURRENT_LIST_DIR}/cmake/unprobe_cli.cmake)

# unprobe_enable(<target>
#     [FORCE_ENABLE]                     on in every build type, not only Debug
#     [ATTACH [CDC <n>]]                 your own USB device (tusb_config.h, descriptors) with
#                                        the log port as CDC instance n (default 0), first
#                                        in the configuration descriptor
#     [VID <hex>] [PID <hex>]            USB identity (default c0de:cafe); the run target passes it on
#     [MANUFACTURER <text>] [PRODUCT <text>]   shown by the OS (default "unprobe" / "unprobe console")
#     [LEVEL error|warn|info|debug|trace]      most verbose level compiled in (default trace)
#     [FORMAT plain|detailed]                  log format (default plain)
#     [BUFFER_SIZE <bytes>]                    log buffer (default 2048)
#     [NO_PANIC_HANDLER] [NO_HARDFAULT_HANDLER] [NO_BOOTSEL_TOUCH] [NO_STACK_MEASURE]
#     [NO_AUTO_INIT]                           call unprobe_init() yourself
#     [NO_RUN_TARGET]                          don't add the `run` / `monitor` targets
#     [RUN_ARGS <args>...])                    extra arguments for `unprobe run`, e.g. --timestamp
function(unprobe_enable target)
    cmake_parse_arguments(PARSE_ARGV 1 U
        "FORCE_ENABLE;ATTACH;NO_PANIC_HANDLER;NO_HARDFAULT_HANDLER;NO_BOOTSEL_TOUCH;NO_STACK_MEASURE;NO_AUTO_INIT;NO_RUN_TARGET"
        "VID;PID;MANUFACTURER;PRODUCT;LEVEL;FORMAT;BUFFER_SIZE;CDC"
        "RUN_ARGS")
    if (U_UNPARSED_ARGUMENTS)
        message(FATAL_ERROR "unprobe_enable: unknown arguments: ${U_UNPARSED_ARGUMENTS}")
    endif()
    if (NOT TARGET ${target})
        message(FATAL_ERROR "unprobe_enable: ${target} is not a target")
    endif()

    if (CMAKE_BUILD_TYPE STREQUAL "Debug" OR U_FORCE_ENABLE OR UNPROBE_FORCE_ENABLE)
        set(enabled TRUE)
        message(STATUS "unprobe: on for ${target} (${CMAKE_BUILD_TYPE} build)")
    else()
        set(enabled FALSE)
        message(STATUS "unprobe: off for ${target} (${CMAKE_BUILD_TYPE} build; Debug or FORCE_ENABLE turns it on)")
    endif()

    # Not target_link_libraries: it would clash with whichever signature (plain or
    # PRIVATE/PUBLIC) the project uses for this target.
    if (enabled)
        set_property(TARGET ${target} APPEND PROPERTY LINK_LIBRARIES unprobe)
        if (NOT U_ATTACH)
            set_property(TARGET ${target} APPEND PROPERTY LINK_LIBRARIES unprobe_tusb_config)
        endif()
    else()
        set_property(TARGET ${target} APPEND PROPERTY LINK_LIBRARIES unprobe_headers)
    endif()

    set(cli_args "")
    if (U_VID)
        string(REGEX REPLACE "^0[xX]" "" U_VID "${U_VID}")
        list(APPEND cli_args --vid ${U_VID})
    endif()
    if (U_PID)
        string(REGEX REPLACE "^0[xX]" "" U_PID "${U_PID}")
        list(APPEND cli_args --pid ${U_PID})
    endif()

    if (enabled)
        set(defs UNPROBE_ENABLED=1)
        if (U_ATTACH)
            # The USB device is the application's: VID/PID only tell the CLI what to look for.
            if (DEFINED U_MANUFACTURER OR DEFINED U_PRODUCT)
                message(FATAL_ERROR "unprobe_enable: with ATTACH the USB strings are in your own descriptors")
            endif()
            list(APPEND defs UNPROBE_ATTACH=1)
            if (DEFINED U_CDC)
                list(APPEND defs UNPROBE_CDC=${U_CDC})
            endif()
            target_link_options(${target} PRIVATE -Wl,--wrap=tud_task_ext -Wl,--wrap=tud_cdc_line_coding_cb)
        else()
            if (U_VID)
                list(APPEND defs UNPROBE_VID=0x${U_VID})
            endif()
            if (U_PID)
                list(APPEND defs UNPROBE_PID=0x${U_PID})
            endif()
            if (DEFINED U_MANUFACTURER)
                list(APPEND defs "UNPROBE_MANUFACTURER=\"${U_MANUFACTURER}\"")
            endif()
            if (DEFINED U_PRODUCT)
                list(APPEND defs "UNPROBE_PRODUCT=\"${U_PRODUCT}\"")
            endif()
        endif()
        if (U_LEVEL)
            string(TOUPPER "${U_LEVEL}" level)
            if (NOT level MATCHES "^(OFF|ERROR|WARN|INFO|DEBUG|TRACE)$")
                message(FATAL_ERROR "unprobe_enable: LEVEL must be off, error, warn, info, debug or trace")
            endif()
            list(APPEND defs UNPROBE_LEVEL=UNPROBE_LEVEL_${level})
        endif()
        if (U_FORMAT)
            string(TOLOWER "${U_FORMAT}" format)
            if (NOT format MATCHES "^(plain|detailed)$")
                message(FATAL_ERROR "unprobe_enable: FORMAT must be plain or detailed (or call unprobe_set_format)")
            endif()
            list(APPEND defs UNPROBE_FORMAT=unprobe_format_${format})
        endif()
        if (U_BUFFER_SIZE)
            list(APPEND defs UNPROBE_BUFFER_SIZE=${U_BUFFER_SIZE})
        endif()
        if (NOT U_NO_AUTO_INIT)
            # unprobe starts before main(); after a panic it halts right before main()
            target_link_options(${target} PRIVATE -Wl,--wrap=main)
        endif()
        foreach (opt NO_PANIC_HANDLER NO_HARDFAULT_HANDLER NO_BOOTSEL_TOUCH NO_STACK_MEASURE NO_AUTO_INIT)
            if (U_${opt})
                list(APPEND defs UNPROBE_${opt}=1)
            endif()
        endforeach()
        if (NOT U_NO_PANIC_HANDLER)
            # The SDK's panic() / hard_assert() go to unprobe; abort() too.
            list(APPEND defs PICO_PANIC_FUNCTION=unprobe_priv_sdk_panic PICO_PANIC_FUNCTION_DOES_NOT_RETURN=1)
            target_link_options(${target} PRIVATE -Wl,--wrap=abort)
        endif()
        # The SDK calls runtime_init_per_core_install_stack_guard() as each core starts; unprobe
        # wraps it (stack.c): core 1 gets a stack guard and stack_usage_core1. With
        # PICO_USE_STACK_GUARDS=1 the wrapper just calls the SDK's own guard.
        list(APPEND defs PICO_RUNTIME_SKIP_INIT_PER_CORE_INSTALL_STACK_GUARD=0)
        target_link_options(${target} PRIVATE -Wl,--wrap=runtime_init_per_core_install_stack_guard)
        target_compile_definitions(${target} PRIVATE ${defs})
        # __FILE__ relative to the project: `src/main.c:12` in logs and panic messages.
        target_compile_options(${target} PRIVATE "-fmacro-prefix-map=${CMAKE_SOURCE_DIR}/=")
        # Debug info, so the CLI can show source lines in an optimized build too. It stays in
        # the ELF on the computer: the flashed image and the code are the same without it.
        if (NOT CMAKE_BUILD_TYPE STREQUAL "Debug")
            target_compile_options(${target} PRIVATE -g)
        endif()

        # unprobe owns the USB port and already sends printf over it.
        get_target_property(stdio_usb ${target} PICO_TARGET_STDIO_USB)
        if (stdio_usb)
            message(STATUS "unprobe: pico_enable_stdio_usb(${target}) is replaced by unprobe (printf goes over the unprobe USB port)")
        endif()
        set_target_properties(${target} PROPERTIES PICO_TARGET_STDIO_USB 0)
    endif()

    if (NOT U_NO_RUN_TARGET)
        if (NOT enabled)
            # No USB log in this build: just flash (needs the BOOTSEL button).
            list(APPEND U_RUN_ARGS --no-monitor)
        endif()
        unprobe_add_run_targets(${target} DEVICE_ARGS ${cli_args} RUN_ARGS ${U_RUN_ARGS})
    endif()
endfunction()
