# rp-unprobe tasks: `just` lists them. Each layer runs the ones below it, and each one can
# also be run alone:
#
#   just verify pico2_w       everything: `just check`, then `just hw-test` on the board
#
#   just check                everything that doesn't need a board: rust + c
#   just check rust           cli + lib + firmware + formatting   just check cli  clippy + tests
#   just check c              C/C++ formatting, clang-tidy, the C++ formatter's tests, builds
#   just check lib            clippy (both chips, every mode) + docs
#   just check fw             clippy on the Rust example and the hardware test firmware
#   just check cli c          several parts
#   just clippy-lib, ...      a single step
#
#   just hw-test pico_w             on the board: rust, c and cpp (sizes + scenarios)
#   just hw-test pico_w rust        one language; `just hw-test pico_w c panic`: one scenario
#   just sizes                      what rp-unprobe costs (no board needed); `--readme` writes
#                                   the tables into the READMEs
#
# CI (.github/workflows/ci.yml) runs these same recipes, so running them before a push runs
# what CI runs.
#
# Recipes run in sh on every OS. On Windows: busybox's sh (`scoop install busybox-lean`,
# then `scoop shim add sh <busybox.exe> sh`) or Git's sh; GitHub's Windows runners have Git's.

# The library only builds for an RP chip (embassy-rp needs a chip feature). It has code
# for each chip and for debug/release, so it is checked for both chips in every mode.
rp2350 := "-p rp-unprobe --target thumbv8m.main-none-eabihf --features embassy-rp/rp235xa"
rp2040 := "-p rp-unprobe --target thumbv6m-none-eabi --features embassy-rp/rp2040"
# On the RP2040 (no atomic compare-and-swap) portable-atomic needs to be told how to do
# atomics; the application does that (critical-section). For a check, which builds nothing
# that runs, a single core can be assumed.
rp2040_check := 'RUSTFLAGS="--cfg portable_atomic_unsafe_assume_single_core"'

# List the recipes
default:
    @just --list --unsorted

# ----- checks (no board needed) ------------------------------------------------------------

# Stops at the first failure.
[doc("Everything without a board, or some parts: `just check rust`, `just check cli c` (rust, cli, lib, fw, c)")]
check *parts="rust c":
    for part in {{ parts }}; do just check-$part || exit 1; done
    @echo "All checks passed ({{ parts }})"

# The Rust workspace: formatting, the CLI, the library, the firmware using it
check-rust: fmt-check check-cli check-lib check-fw

# The CLI (and the xtask): clippy and the tests
check-cli: clippy-cli test

# Needs both targets: rustup target add thumbv8m.main-none-eabihf thumbv6m-none-eabi
[doc("The library: clippy for both chips in every mode, and the docs")]
check-lib: clippy-lib doc

# The C/C++ library: formatting, clang-tidy, the C++ formatter's tests, every example and the
# hardware test firmware for both boards
check-c: fmt-c-check tidy-c test-cpp build-c

# Fix what can be fixed automatically: formatting and clippy's machine-applicable suggestions
fix:
    cargo clippy --fix --allow-dirty --allow-staged -p unprobe-cli --all-targets
    cargo clippy --fix --allow-dirty --allow-staged {{ rp2350 }}
    just fmt

# ----- formatting --------------------------------------------------------------------------

# Format the library and the CLI (needs nightly rustfmt, see rustfmt.toml)
fmt:
    cargo +nightly fmt --all
    cd hwtest/rust && cargo +nightly fmt
    cd examples/rust && cargo +nightly fmt

# Check the formatting (lists the unformatted files; `just fmt` fixes them)
fmt-check:
    cargo +nightly fmt --all --check -- -l
    cd hwtest/rust && cargo +nightly fmt --check -- -l
    cd examples/rust && cargo +nightly fmt --check -- -l

# ----- lints -------------------------------------------------------------------------------

# Clippy on the library and the CLI
clippy: clippy-cli clippy-lib

# Clippy on the CLI (with its tests) and the xtask
clippy-cli:
    cargo clippy -q --locked -p unprobe-cli -p xtask --all-targets -- -D warnings

# Clippy on the library: RP2350 and RP2040, each debug, release, release with force-enable
# and without default features
clippy-lib:
    cargo clippy -q --locked {{ rp2350 }} -- -D warnings
    cargo clippy -q --locked {{ rp2350 }} --release -- -D warnings
    cargo clippy -q --locked {{ rp2350 }} --release --features force-enable -- -D warnings
    cargo clippy -q --locked {{ rp2350 }} --no-default-features -- -D warnings
    {{ rp2040_check }} cargo clippy -q --locked {{ rp2040 }} -- -D warnings
    {{ rp2040_check }} cargo clippy -q --locked {{ rp2040 }} --release -- -D warnings
    {{ rp2040_check }} cargo clippy -q --locked {{ rp2040 }} --release --features force-enable -- -D warnings
    {{ rp2040_check }} cargo clippy -q --locked {{ rp2040 }} --no-default-features -- -D warnings

# Firmware that uses the library, as a user builds it: the example (examples/rust) and the
# hardware test firmware (hwtest/rust, also with force-enable and without rp-unprobe), for
# both chips, debug and release
check-fw:
    for t in thumbv8m.main-none-eabihf thumbv6m-none-eabi; do         for p in "" --release; do             (cd examples/rust && cargo clippy -q --locked --target $t $p -- -D warnings) || exit 1;             (cd hwtest/rust && cargo clippy -q --locked --target $t $p --features full -- -D warnings) || exit 1;             (cd hwtest/rust && cargo clippy -q --locked --target $t $p --bin size -- -D warnings) || exit 1;         done;         (cd hwtest/rust && cargo clippy -q --locked --target $t --release --features full,force-enable -- -D warnings) || exit 1;     done

# Build the library's docs as docs.rs does, with rustdoc warnings as errors
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc -q --locked --no-deps {{ rp2350 }}

# ----- tests -------------------------------------------------------------------------------

# Run the tests of the CLI and the xtask (the library only builds for the RP chips)
test:
    cargo test -q --locked -p unprobe-cli -p xtask

# ----- C/C++ (c-port/) ---------------------------------------------------------------------
#
# The C library has no build of its own: it is an INTERFACE library, compiled into each
# example. So it is checked and built through the examples, like the Rust library: for the
# Pico 2 W (RP2350) and the Pico W (RP2040), in debug and in release (unprobe off). Needs
# PICO_SDK_PATH (and FREERTOS_KERNEL_PATH for the FreeRTOS example), arm-none-eabi-gcc,
# cmake, ninja, clang-format and clang-tidy (the same version as CI: 23).

# C/C++ sources (tracked and new; not the build output)
c_files := "git ls-files -co --exclude-standard -- '*.c' '*.h' '*.cpp' '*.hpp' | grep -v /build/"
# The examples are only built here: the CLI is never downloaded.
cmake_flags := "-DUNPROBE_CLI_DOWNLOAD=OFF"
c_examples := "c cpp c-attach freertos"
c_presets := "pico2_w pico_w pico2_w-release pico_w-release"

# Format the C/C++ code
fmt-c:
    {{ c_files }} | xargs clang-format -i

# Check the C/C++ formatting
fmt-c-check:
    {{ c_files }} | xargs clang-format --dry-run --Werror

# The library's sources only exist in debug: in release only the API stubs remain.
[doc("clang-tidy on the C library, the C++ header and the examples: both boards, debug and release")]
tidy-c: \
    (tidy "c" "pico2_w" "c-port/src/*.c examples/c/main.c") \
    (tidy "c" "pico_w" "c-port/src/*.c examples/c/main.c") \
    (tidy "c" "pico2_w-release" "examples/c/main.c") \
    (tidy "c" "pico_w-release" "examples/c/main.c") \
    (tidy-cpp "cpp" "pico2_w" "examples/cpp/main.cpp") \
    (tidy-cpp "cpp" "pico_w" "examples/cpp/main.cpp") \
    (tidy-cpp "cpp" "pico2_w-release" "examples/cpp/main.cpp") \
    (tidy-cpp "cpp" "pico_w-release" "examples/cpp/main.cpp") \
    (tidy "c-attach" "pico2_w" "c-port/src/usb.c examples/c-attach/*.c") \
    (tidy "c-attach" "pico_w" "c-port/src/usb.c examples/c-attach/*.c") \
    (tidy "freertos" "pico2_w" freertos_tidy) \
    (tidy "freertos" "pico_w" freertos_tidy)

# The FreeRTOS kernel's CMake defines PICO_CONFIG_RTOS_ADAPTER_HEADER (a path) on the
# command line, which bugprone-macro-parentheses reports; not our code.
freertos_tidy := "--checks=-bugprone-macro-parentheses examples/freertos/main.c"

# clang-tidy on `files` with an example's compile database (configures the example first if
# needed); every warning is an error
[private]
tidy example preset files:
    test -f examples/{{ example }}/build/{{ preset }}/compile_commands.json || (cd examples/{{ example }} && cmake --preset {{ preset }} {{ cmake_flags }} > /dev/null)
    clang-tidy --quiet --warnings-as-errors='*' -p examples/{{ example }}/build/{{ preset }} {{ files }}

# The same for C++. clang-tidy (unlike clangd's --query-driver) can't ask arm-none-eabi-g++
# where its C++ library is, so it is asked here, with the board's CPU flags (the multilib).
# MSYS2_ARG_CONV_EXCL: Git's sh on Windows would mangle the D:/... paths in the arguments.
[private]
tidy-cpp example preset files:
    test -f examples/{{ example }}/build/{{ preset }}/compile_commands.json || (cd examples/{{ example }} && cmake --preset {{ preset }} {{ cmake_flags }} > /dev/null)
    db=examples/{{ example }}/build/{{ preset }}; \
    flags=$(grep '\.cpp\.obj' $db/compile_commands.json | head -1 | grep -oE ' -m(cpu|thumb|arch|float-abi|cmse)[=a-z0-9+._-]*' | tr '\n' ' '); \
    includes=$(arm-none-eabi-g++ $flags -xc++ -E -v - < /dev/null 2>&1 | sed -n '/search starts here:/,/End of search list/p' | grep 'c++' | sed 's/^ */--extra-arg=-isystem/' | tr '\n' ' '); \
    MSYS2_ARG_CONV_EXCL='*' clang-tidy --quiet --warnings-as-errors='*' -p $db $includes {{ files }}

# Build every C/C++ example and the hardware test firmware for both boards, debug and release
build-c:
    for ex in {{ c_examples }}; do for preset in {{ c_presets }}; do just c-example $ex $preset || exit 1; done; done
    for preset in {{ c_presets }}; do (cd hwtest/c && cmake --preset $preset {{ cmake_flags }} > /dev/null && cmake --build --preset $preset) || exit 1; done

# The C++ formatter (unprobe.hpp) on the computer: every `{}` spec, with unprobe on, and that
# the header compiles with it off. Needs a C++17 compiler for the computer (CXX, or g++).
test-cpp:
    mkdir -p target/test-cpp
    ${CXX:-g++} -std=c++17 -Wall -Wextra -Werror -Ic-port/tests/host -Ic-port/include c-port/tests/format.cpp -o target/test-cpp/format
    target/test-cpp/format
    ${CXX:-g++} -std=c++17 -Wall -Wextra -Werror -Ic-port/tests/host -Ic-port/include -O0 -c -DUNPROBE_ENABLED=0 c-port/tests/release.cpp -o target/test-cpp/release.o
    if ${NM:-nm} target/test-cpp/release.o | grep -q never_called; then echo "C++ release: an argument of a macro is still evaluated"; exit 1; fi
    @echo "C++ release: the macros evaluate nothing"

# Build one C/C++ example: `just c-example cpp pico_w`
c-example name preset="pico2_w":
    cd examples/{{ name }} && cmake --preset {{ preset }} {{ cmake_flags }} > /dev/null && cmake --build --preset {{ preset }}

# ----- on the board ------------------------------------------------------------------------

# Everything, from start to end: the checks without a board, then the hardware tests on it
[doc("Everything: `just check`, then the hardware tests on the plugged-in board (pico2_w or pico_w)")]
verify board:
    just check
    just hw-test {{ board }}

# What rp-unprobe costs in flash and RAM, per feature, debug and release, for both chips and
# every language. No board needed. `just sizes --readme` also writes the tables into the
# READMEs.
sizes *args:
    cargo xtask sizes {{ args }}

# Sizes, then every scenario. See hwtest/README.md.
[doc("On the plugged-in board, Rust + C + C++, or some: `just hw-test pico_w rust`, `just hw-test pico2_w c panic`")]
hw-test board="pico2_w" *args:
    cargo xtask hw-test {{ board }} {{ args }}
