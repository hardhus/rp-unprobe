# Finds the `unprobe` CLI, or downloads the prebuilt one from the GitHub release that
# matches this library, so C/C++ users don't need Rust.
#
#   UNPROBE_CLI            path to the CLI (set it to skip the search)
#   UNPROBE_CLI_DOWNLOAD   OFF: never download, only look in PATH

option(UNPROBE_CLI_DOWNLOAD "rp-unprobe: download the prebuilt unprobe CLI when it is not in PATH (or older)" ON)

set(UNPROBE_RELEASE_URL "https://github.com/hardhus/rp-unprobe/releases/download"
    CACHE STRING "rp-unprobe: where the prebuilt CLI is downloaded from")

# The Rust target name of the host, as used in the release archive names.
function(_unprobe_host_target out)
    set(arch "${CMAKE_HOST_SYSTEM_PROCESSOR}")
    string(TOLOWER "${arch}" arch)
    if (arch MATCHES "^(arm64|aarch64)$")
        set(arch aarch64)
    elseif (arch MATCHES "^(amd64|x86_64|x64)$")
        set(arch x86_64)
    else()
        set(${out} "" PARENT_SCOPE)
        return()
    endif()
    if (CMAKE_HOST_WIN32)
        # Windows on Arm runs the x86_64 build.
        set(${out} "x86_64-pc-windows-msvc" PARENT_SCOPE)
    elseif (CMAKE_HOST_APPLE)
        set(${out} "${arch}-apple-darwin" PARENT_SCOPE)
    elseif (CMAKE_HOST_UNIX)
        set(${out} "${arch}-unknown-linux-musl" PARENT_SCOPE)
    else()
        set(${out} "" PARENT_SCOPE)
    endif()
endfunction()

# The version a CLI reports (`unprobe 0.3.0`), or "" if it doesn't run.
function(_unprobe_cli_version cli out)
    execute_process(COMMAND "${cli}" --version
        OUTPUT_VARIABLE text ERROR_QUIET RESULT_VARIABLE rc TIMEOUT 10)
    if (rc EQUAL 0 AND text MATCHES "([0-9]+\\.[0-9]+\\.[0-9]+)")
        set(${out} "${CMAKE_MATCH_1}" PARENT_SCOPE)
    else()
        set(${out} "" PARENT_SCOPE)
    endif()
endfunction()

function(_unprobe_download_cli out)
    set(${out} "" PARENT_SCOPE)
    _unprobe_host_target(host)
    if (NOT host)
        message(WARNING "unprobe: no prebuilt CLI for this computer (${CMAKE_HOST_SYSTEM_NAME} ${CMAKE_HOST_SYSTEM_PROCESSOR}); install it with `cargo install unprobe-cli`")
        return()
    endif()
    if (CMAKE_VERSION VERSION_LESS 3.18)
        message(WARNING "unprobe: downloading the CLI needs CMake 3.18; install it with `cargo install unprobe-cli`")
        return()
    endif()
    if (CMAKE_HOST_WIN32)
        set(ext zip)
        set(exe unprobe.exe)
    else()
        set(ext tar.gz)
        set(exe unprobe)
    endif()
    set(dir "${CMAKE_BINARY_DIR}/_unprobe/cli-${UNPROBE_VERSION}")
    set(cli "${dir}/${exe}")
    if (NOT EXISTS "${cli}")
        set(url "${UNPROBE_RELEASE_URL}/v${UNPROBE_VERSION}/unprobe-${host}.${ext}")
        set(archive "${CMAKE_BINARY_DIR}/_unprobe/unprobe-${host}.${ext}")
        message(STATUS "unprobe: downloading the CLI: ${url}")
        file(DOWNLOAD "${url}" "${archive}" STATUS status TLS_VERIFY ON)
        list(GET status 0 code)
        if (NOT code EQUAL 0)
            list(GET status 1 reason)
            file(REMOVE "${archive}")
            message(WARNING "unprobe: CLI download failed (${reason}). Install it with `cargo install unprobe-cli`, or set UNPROBE_CLI to its path.")
            return()
        endif()
        file(ARCHIVE_EXTRACT INPUT "${archive}" DESTINATION "${dir}")
        file(REMOVE "${archive}")
        if (NOT EXISTS "${cli}")
            message(WARNING "unprobe: ${exe} not found in the downloaded archive")
            return()
        endif()
        if (NOT CMAKE_HOST_WIN32)
            file(CHMOD "${cli}" PERMISSIONS OWNER_READ OWNER_WRITE OWNER_EXECUTE GROUP_READ GROUP_EXECUTE WORLD_READ WORLD_EXECUTE)
        endif()
    endif()
    set(${out} "${cli}" PARENT_SCOPE)
endfunction()

# Sets UNPROBE_CLI (cache) once per build directory.
function(_unprobe_find_cli)
    if (UNPROBE_CLI)
        return()
    endif()
    find_program(found unprobe HINTS "$ENV{HOME}/.cargo/bin" "$ENV{USERPROFILE}/.cargo/bin" NO_CACHE)
    if (found)
        _unprobe_cli_version("${found}" version)
        if (version AND NOT version VERSION_LESS UNPROBE_VERSION)
            message(STATUS "unprobe: using the CLI ${found} (${version})")
            set(UNPROBE_CLI "${found}" CACHE FILEPATH "rp-unprobe: path to the unprobe CLI")
            return()
        endif()
        if (NOT UNPROBE_CLI_DOWNLOAD)
            message(STATUS "unprobe: using the CLI ${found} (${version}; ${UNPROBE_VERSION} is current)")
            set(UNPROBE_CLI "${found}" CACHE FILEPATH "rp-unprobe: path to the unprobe CLI")
            return()
        endif()
        message(STATUS "unprobe: ${found} is version ${version}, older than this library (${UNPROBE_VERSION})")
    endif()
    if (UNPROBE_CLI_DOWNLOAD)
        _unprobe_download_cli(cli)
        if (cli)
            message(STATUS "unprobe: using the CLI ${cli}")
            set(UNPROBE_CLI "${cli}" CACHE FILEPATH "rp-unprobe: path to the unprobe CLI")
            return()
        endif()
    endif()
    if (found)
        set(UNPROBE_CLI "${found}" CACHE FILEPATH "rp-unprobe: path to the unprobe CLI")
    endif()
endfunction()

# Adds `run_<target>` / `monitor_<target>`, and `run` / `monitor` for the first target.
#   run:     flash (rebooting the running firmware into BOOTSEL) and stream the log
#   monitor: only stream the log (reconnects after resets)
function(unprobe_add_run_targets target)
    cmake_parse_arguments(PARSE_ARGV 1 A "" "" "DEVICE_ARGS;RUN_ARGS")
    _unprobe_find_cli()
    # In crash reports, the Pico SDK's and FreeRTOS's source files are library code: shown
    # with where your code called them (the CLI finds the SDK by its folder name, but not
    # under every name, and FreeRTOS not at all).
    set(lib_dirs)
    foreach (dir IN ITEMS "${PICO_SDK_PATH}" "${FREERTOS_KERNEL_PATH}")
        if (dir)
            list(APPEND lib_dirs --lib-dir "${dir}")
        endif()
    endforeach()
    if (UNPROBE_CLI)
        set(run_cmd "${UNPROBE_CLI}" run ${A_DEVICE_ARGS} ${lib_dirs} ${A_RUN_ARGS}
            "$<TARGET_FILE:${target}>")
        set(monitor_cmd "${UNPROBE_CLI}" monitor ${A_DEVICE_ARGS} ${lib_dirs}
            --elf "$<TARGET_FILE:${target}>")
    else()
        set(msg "unprobe CLI not found: install it with `cargo install unprobe-cli`, or set UNPROBE_CLI to its path")
        set(run_cmd "${CMAKE_COMMAND}" -E echo "${msg}" COMMAND "${CMAKE_COMMAND}" -E false)
        set(monitor_cmd ${run_cmd})
    endif()

    foreach (name run_${target} run)
        if (NOT TARGET ${name})
            add_custom_target(${name}
                COMMAND ${run_cmd}
                DEPENDS ${target}
                WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}"
                USES_TERMINAL
                VERBATIM
                COMMENT "unprobe: flashing ${target}")
        endif()
    endforeach()
    foreach (name monitor_${target} monitor)
        if (NOT TARGET ${name})
            add_custom_target(${name}
                COMMAND ${monitor_cmd}
                WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}"
                USES_TERMINAL
                VERBATIM)
        endif()
    endforeach()
endfunction()
