// The C++ formatter (unprobe.hpp) on the computer: `just test-cpp`. The C library is replaced
// by the few functions below, which write into a string; every `{}` spec is checked against
// what it must print. (release.cpp checks that the header compiles with unprobe off.)
#define UNPROBE_ENABLED 1

#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <string>
#include <string_view>

#include "unprobe.hpp"

// ----- the C library, writing into a string ------------------------------------------------

struct unprobe_out {
    std::string text;
};

namespace {
std::string last_line;
unprobe_format_fn format_fn = nullptr;
int failures = 0;
} // namespace

extern "C" {
void unprobe_out_write(unprobe_out_t *out, const char *text, size_t len) {
    out->text.append(text, len);
}
void unprobe_out_puts(unprobe_out_t *out, const char *text) {
    out->text += text;
}
void unprobe_out_vprintf(unprobe_out_t *out, const char *fmt, va_list args) {
    char buf[4096];
    std::vsnprintf(buf, sizeof buf, fmt, args);
    out->text += buf;
}
void unprobe_out_printf(unprobe_out_t *out, const char *fmt, ...) {
    va_list args;
    va_start(args, fmt);
    unprobe_out_vprintf(out, fmt, args);
    va_end(args);
}
void unprobe_out_message(unprobe_out_t *out, const unprobe_record_t *r) {
    r->write_message(out, r);
}
void unprobe_format_plain(unprobe_out_t *out, const unprobe_record_t *r) {
    unprobe_out_message(out, r);
}
void unprobe_format_detailed(unprobe_out_t *out, const unprobe_record_t *r) {
    unprobe_out_message(out, r);
}
void unprobe_priv_log_record(const unprobe_record_t *r) {
    unprobe_out out;
    (format_fn ? format_fn : unprobe_format_plain)(&out, r);
    last_line = out.text;
}
void unprobe_set_format(unprobe_format_fn fn) {
    format_fn = fn;
}
void unprobe_set_level(int /*level*/) {}
bool unprobe_stack_usage(unprobe_stack_usage_t * /*usage*/) {
    return false;
}
bool unprobe_stack_usage_core1(unprobe_stack_usage_t * /*usage*/) {
    return false;
}
void unprobe_init(void) {}
void unprobe_reboot_to_bootsel(void) {
    std::abort();
}
void unprobe_priv_panic_record(const unprobe_record_t * /*r*/) {
    std::abort();
}
void panic(const char * /*fmt*/, ...) {
    std::abort();
}
void reset_usb_boot(uint32_t /*gpio_mask*/, uint32_t /*disable_mask*/) {
    std::abort();
}
}

// ----- the checks ----------------------------------------------------------------------------

namespace {

void expect(int line, std::string_view want) {
    if (last_line != want) {
        std::printf("format.cpp:%d: want [%.*s]\n               got  [%s]\n", line,
                    static_cast<int>(want.size()), want.data(), last_line.c_str());
        failures++;
    }
}

// Logs with unprobe::info and compares the line.
#define CHECK(want, ...)                                                                           \
    do {                                                                                           \
        unprobe::info(__VA_ARGS__);                                                                \
        expect(__LINE__, want);                                                                    \
    } while (0)

struct Point {
    int x;
    int y;
};
// Found by argument-dependent lookup, like Display in Rust.
void unprobe_format(unprobe::Out &out, const Point &p) {
    out.print("({}, {})", p.x, p.y);
}

enum class Mode : std::uint8_t { Fast = 3 };

void integers() {
    CHECK("42", "{}", 42);
    CHECK("-5", "{}", -5);
    CHECK("4294967295", "{}", 4294967295U);
    CHECK("-9000000000", "{}", -9000000000LL);
    CHECK("18446744073709551615", "{}", UINT64_MAX);
    CHECK("-128", "{}", static_cast<std::int8_t>(-128));
    CHECK("ff", "{:x}", static_cast<std::int8_t>(-1));
    CHECK("ffffffff", "{:x}", -1);
    CHECK("FF", "{:X}", 255);
    CHECK("0xff", "{:#x}", 255);
    CHECK("0x00ff", "{:#06x}", 255);
    CHECK("17", "{:o}", 15);
    CHECK("000042", "{:06}", 42);
    CHECK("    42", "{:>6}", 42);
    CHECK("42    |", "{:<6}|", 42);
}

void binary() {
    CHECK("101", "{:b}", 5);
    CHECK("0b101", "{:#b}", 5);
    CHECK("00000101", "{:08b}", 5);
    CHECK("0b000101", "{:#08b}", 5);
    CHECK("  0b101", "{:>#7b}", 5);
    CHECK("11111111", "{:b}", static_cast<std::uint8_t>(255));
    CHECK("0", "{:b}", 0);
    CHECK("0b000000", "{:#08b}", 0);
    CHECK("0b101   |", "{:<#8b}|", 5);
    CHECK("101", "{:.1b}", 5); // a precision doesn't cut digits
}

void floats() {
    CHECK("3.14", "{:.2}", 3.14159);
    CHECK("21.5", "{}", 21.5F);
    CHECK("1.23e+03", "{:.2e}", 1234.5);
    CHECK("1.23E+03", "{:.2E}", 1234.5);
    CHECK("  2.50", "{:6.2f}", 2.5);
}

void text_and_others() {
    CHECK("hello", "{}", "hello");
    CHECK("sv", "{}", std::string_view("sv"));
    CHECK("str", "{}", std::string("str"));
    CHECK("  ab|", "{:>4}|", "ab");
    CHECK("ab  |", "{:<4}|", "ab");
    CHECK("abc", "{:.3}", "abcdef");
    CHECK("|", "{:.0}|", "abcdef");
    CHECK("  abc|", "{:>5.3}|", std::string_view("abcdef"));
    CHECK("42", "{:.1}", 42); // a precision doesn't cut digits
    const char *null_str = nullptr;
    CHECK("(null)", "{}", null_str);
    CHECK("c", "{}", 'c');
    CHECK("true false", "{} {}", true, false);
    CHECK("nullptr", "{}", nullptr);
    CHECK("0x00001234", "{}",
          reinterpret_cast<void *>(0x1234)); // NOLINT(performance-no-int-to-ptr)
    CHECK("3", "{}", Mode::Fast);
    CHECK("(1, 2)", "{}", Point{1, 2});
}

void volatiles() {
    volatile int counter = 7;
    volatile std::uint32_t ticks = 0xdead;
    volatile bool flag = true;
    volatile float temperature = 21.5F;
    CHECK("7 0xdead true 21.5", "{} {:#x} {} {}", counter, ticks, flag, temperature);
}

void placeholders() {
    CHECK("{}", "{{}}");
    CHECK("a {b}", "a {{{}}}", "b");
    CHECK("1 {?}", "{} {}", 1);
    CHECK("1", "{}", 1, 2);
    CHECK("no args", "no args");
}

void limits() {
    // Width and precision are capped at 999: a typo doesn't make a line of a billion spaces.
    CHECK(std::string(998, ' ') + "x", "{:>9999999999}", "x");
    unprobe::info("{:.9999999999}", 1.0);
    if (last_line.size() != 1001) { // "1." and 999 digits
        std::printf("format.cpp:%d: precision not capped (%zu chars)\n", __LINE__,
                    last_line.size());
        failures++;
    }
}

void own_format() {
    unprobe::set_format([](unprobe::Out &out, const unprobe::Record &r) {
        out.print("<{}> ", unprobe::level_name(r.level));
        out.message(r);
    });
    CHECK("<INFO> hi 1", "hi {}", 1);
    unprobe::warn("careful");
    expect(__LINE__, "<WARN> careful");
    // Back to the plain format, also with a null function.
    unprobe::set_format(static_cast<unprobe::FormatFn>(nullptr));
    CHECK("plain", "plain");
}

} // namespace

// The macros log like the functions, and evaluate their arguments once.
void macros() {
    int calls = 0;
    auto next = [&calls] { return ++calls; };
    UNPROBE_INFO("call {}", next());
    expect(__LINE__, "call 1");
    UNPROBE_WARN("w {}", 2);
    expect(__LINE__, "w 2");
    if (calls != 1) {
        std::printf("line %d: the argument was evaluated %d times\n", __LINE__, calls);
        failures++;
    }
    static_assert(unprobe::enabled);
}

int main() {
    macros();
    integers();
    binary();
    floats();
    text_and_others();
    volatiles();
    placeholders();
    limits();
    own_format();
    if (failures) {
        std::printf("%d check(s) failed\n", failures);
        return 1;
    }
    std::printf("C++ formatter: all checks passed\n");
    return 0;
}
