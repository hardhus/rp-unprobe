// rp-unprobe for C++ (C++17): type-safe `{}` formatting on top of unprobe.h.
//
//     #include "unprobe.hpp"
//
//     int main() {
//         unprobe::info("hello from {}", "unprobe");
//         unprobe::warn("temperature {:.1} C, raw 0x{:04x}", 23.46, 0x1f2);
//         if (auto s = unprobe::stack_usage()) {
//             unprobe::debug("stack: {} of {} bytes", s->used, s->size);
//         }
//         unprobe::panic("sensor {} not found", 3);
//     }
//
// Placeholders: {} (next argument), {{ and }} for braces, and an optional spec
// {:[<|>][#][0][width][.precision][type]} with type x X o b (integers), e E f g (floats).
// Width and precision are capped at 999. Too few arguments print {?}; extra ones are ignored.
//
// Your own types: define `void unprobe_format(unprobe::Out &out, const T &value)` next to
// the type (found by argument-dependent lookup), like Display in Rust:
//
//     void unprobe_format(unprobe::Out &out, const Point &p) { out.print("({}, {})", p.x, p.y); }
//
// With unprobe off every call is empty and nothing ends up in the binary. Unlike the C macros
// these are functions, so their arguments are still evaluated: a call with side effects in
// an argument (unprobe::info("{}", next())) still makes that call. For those, the macros
// UNPROBE_INFO("{}", next()) (and UNPROBE_ERROR, _WARN, _DEBUG, _TRACE) or a block in
// `if constexpr (unprobe::enabled)` leave nothing behind, not even the arguments.
#ifndef UNPROBE_HPP
#define UNPROBE_HPP

// The Pico SDK selects C++11 (pico_sdk_init sets CMAKE_CXX_STANDARD 11). unprobe.h works
// with that; this header needs C++17.
#if __cplusplus < 201703L
#error                                                                                             \
    "unprobe.hpp needs C++17: add target_compile_features(<your target> PRIVATE cxx_std_17), or include unprobe.h for the C API"
#endif

#include "unprobe.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <optional>
#include <string_view>
#include <type_traits>
#include <utility>

namespace unprobe {

// NOLINTNEXTLINE(performance-enum-size): the same int as the C API's UNPROBE_LEVEL_*
enum class Level : int {
    Error = UNPROBE_LEVEL_ERROR,
    Warn = UNPROBE_LEVEL_WARN,
    Info = UNPROBE_LEVEL_INFO,
    Debug = UNPROBE_LEVEL_DEBUG,
    Trace = UNPROBE_LEVEL_TRACE,
};

// One log call: level, file, line, func (see unprobe.h).
using Record = unprobe_record_t;

inline const char *level_name(Level level) {
    return unprobe_level_name(static_cast<int>(level));
}

// A format string with the place it is used (filled in by the compiler).
struct FormatString {
    const char *text;
    const char *file;
    int line;
    const char *func;
    // Built from a string literal on purpose: unprobe::info("x = {}", x).
    // NOLINTNEXTLINE(cppcoreguidelines-explicit-constructor,misc-explicit-constructor)
    constexpr FormatString(const char *text_, const char *file_ = __builtin_FILE(),
                           int line_ = __builtin_LINE(), const char *func_ = __builtin_FUNCTION())
        : text(text_), file(file_), line(line_), func(func_) {}
};

// A placeholder's spec: {:>08.3x}
struct Spec {
    bool left = false;
    bool alt = false;
    bool zero = false;
    int width = -1;
    int precision = -1;
    char type = 0;
};

class Out;

namespace detail {
using ArgFn = void (*)(Out &, const void *, const Spec &);
struct Arg {
    const void *value;
    ArgFn write;
};
struct Message {
    const char *fmt = nullptr;
    const Arg *args = nullptr;
    std::size_t count = 0;
};
inline void format_args(Out &out, const char *fmt, const Arg *args, std::size_t count);
template <class T> Arg make_arg(const T &value);
} // namespace detail

// Where a format function writes to: text, `{}` formatting, or the log message.
class Out {
  public:
    explicit Out(unprobe_out_t *raw) : raw_(raw) {}

    void write(const char *text, std::size_t len) { unprobe_out_write(raw_, text, len); }
    void write(std::string_view text) { write(text.data(), text.size()); }

    template <class... A> void print(const char *fmt, const A &...args) {
#if UNPROBE_ENABLED
        const detail::Arg list[sizeof...(A) + 1] = {detail::make_arg(args)...};
        detail::format_args(*this, fmt, list, sizeof...(A));
#else
        (void)fmt;
        ((void)&args, ...); // not read: no side effect, also for volatile values
#endif
    }

    // The message of a log call (for your own log format).
    void message(const Record &r) { unprobe_out_message(raw_, &r); }

    // printf-style, for what `{}` can't do.
    template <class... A> void printf(const char *fmt, A... args) {
        unprobe_out_printf(raw_, fmt, args...);
    }

    [[nodiscard]] unprobe_out_t *raw() const { return raw_; }

  private:
    unprobe_out_t *raw_;
};

// ----- formatting values -------------------------------------------------------------

namespace detail {

inline char *put_number(char *p, int n) {
    char digits[12];
    int i = 0;
    do {
        digits[i++] = static_cast<char>('0' + (n % 10));
        n /= 10;
    } while (n);
    while (i) {
        *p++ = digits[--i];
    }
    return p;
}

// printf for one value with the flags/width/precision of `spec`.
template <class V> void printf_value(Out &out, const Spec &spec, const char *conv, V value) {
    char fmt[32];
    char *p = fmt;
    *p++ = '%';
    if (spec.left) {
        *p++ = '-';
    }
    if (spec.alt) {
        *p++ = '#';
    }
    if (spec.zero) {
        *p++ = '0';
    }
    if (spec.width > 0) {
        p = put_number(p, spec.width);
    }
    if (spec.precision >= 0) {
        *p++ = '.';
        p = put_number(p, spec.precision);
    }
    for (const char *c = conv; *c;) {
        *p++ = *c++;
    }
    *p = 0;
    unprobe_out_printf(out.raw(), fmt, value);
}

// The most a width or precision can be: a typo can't make a line of a billion spaces.
constexpr int max_width = 999;

inline void pad(Out &out, int n) {
    for (; n > 0; n--) {
        out.write(" ", 1);
    }
}

inline void write_str(Out &out, std::string_view s, const Spec &spec) {
    if (spec.precision >= 0 && static_cast<std::size_t>(spec.precision) < s.size()) {
        // Not substr(): it can throw, which links libstdc++'s exception and terminate code
        // (with the demangler, ~55 KB) even with exceptions off. remove_suffix doesn't.
        s.remove_suffix(s.size() - static_cast<std::size_t>(spec.precision));
    }
    const int fill = spec.width - static_cast<int>(s.size());
    if (!spec.left) {
        pad(out, fill);
    }
    out.write(s);
    if (spec.left) {
        pad(out, fill);
    }
}

// {:b}: the bits, without leading zeros unless the spec pads with them.
template <class U> void write_binary(Out &out, U bits, const Spec &spec) {
    char buf[(sizeof(U) * 8) + 2];
    char *end = buf + sizeof buf;
    char *p = end;
    do {
        *--p = static_cast<char>('0' + (bits & 1));
        bits >>= 1;
    } while (bits);
    if (spec.zero && !spec.left) {
        // The zeros go between the prefix and the digits: {:#08b} is 0b000101.
        int digits = static_cast<int>(end - p);
        if (spec.alt) {
            out.write("0b", 2);
            digits += 2;
        }
        for (int i = digits; i < spec.width; i++) {
            out.write("0", 1);
        }
        out.write(p, static_cast<std::size_t>(end - p));
    } else {
        if (spec.alt) {
            *--p = 'b';
            *--p = '0';
        }
        // A precision doesn't cut digits, as for the other integers.
        Spec s = spec;
        s.precision = -1;
        write_str(out, std::string_view(p, static_cast<std::size_t>(end - p)), s);
    }
}

template <class T> void write_int(Out &out, T value, const Spec &spec) {
    if (spec.type == 'b') {
        write_binary(out, static_cast<std::make_unsigned_t<T>>(value), spec);
        return;
    }
    Spec s = spec;
    s.precision = -1;
    const bool hex = spec.type == 'x' || spec.type == 'X' || spec.type == 'o';
    constexpr char decimal = std::is_signed_v<T> ? 'd' : 'u';
    const char conv = hex ? spec.type : decimal;
    // Hex and octal print the bits, as unsigned. Up to 32 bits without `ll`: no 64-bit
    // division, and it works with PICO_PRINTF_SUPPORT_LONG_LONG=0.
    using Unsigned = std::make_unsigned_t<T>;
    if constexpr (sizeof(T) <= sizeof(int)) {
        const char narrow[2] = {conv, 0};
        if (hex || !std::is_signed_v<T>) {
            printf_value(out, s, narrow, static_cast<unsigned>(static_cast<Unsigned>(value)));
        } else {
            printf_value(out, s, narrow, static_cast<int>(value));
        }
    } else {
        const char full[4] = {'l', 'l', conv, 0};
        if (hex || !std::is_signed_v<T>) {
            printf_value(out, s, full,
                         static_cast<unsigned long long>(static_cast<Unsigned>(value)));
        } else {
            printf_value(out, s, full, static_cast<long long>(value));
        }
    }
}

// The printf conversion for a float: the spec's type, else `f` with a precision, `g` without.
inline char float_conv(const Spec &spec) {
    switch (spec.type) {
    case 'e':
    case 'E':
    case 'f':
    case 'g':
        return spec.type;
    default:
        return spec.precision >= 0 ? 'f' : 'g';
    }
}

inline void write_float(Out &out, double value, const Spec &spec) {
    const char conv[2] = {float_conv(spec), 0};
    printf_value(out, spec, conv, value);
}

// Your own types: unprobe_format(Out &, const T &), found by argument-dependent lookup.
template <class T, class = void> struct has_format : std::false_type {};
template <class T>
struct has_format<
    T, std::void_t<decltype(unprobe_format(std::declval<Out &>(), std::declval<const T &>()))>>
    : std::true_type {};

template <class T> void write_value(Out &out, const T &value, const Spec &spec) {
    using U = std::decay_t<T>;
    if constexpr (has_format<U>::value) {
        (void)spec;
        unprobe_format(out, value);
    } else if constexpr (std::is_same_v<U, bool>) {
        write_str(out, value ? "true" : "false", spec);
    } else if constexpr (std::is_same_v<U, char>) {
        if (spec.type && spec.type != 'c') {
            write_int(out, static_cast<int>(value), spec);
        } else {
            write_str(out, std::string_view(&value, 1), spec);
        }
        // NOLINTNEXTLINE(bugprone-branch-clone): `if constexpr`, the branches are for other types
    } else if constexpr (std::is_integral_v<U>) {
        write_int(out, value, spec);
    } else if constexpr (std::is_enum_v<U>) {
        write_int(out, static_cast<std::underlying_type_t<U>>(value), spec);
    } else if constexpr (std::is_floating_point_v<U>) {
        write_float(out, static_cast<double>(value), spec);
    } else if constexpr (std::is_same_v<U, std::nullptr_t>) {
        // Before the string_view case: nullptr converts to one (and would be read).
        write_str(out, "nullptr", spec);
    } else if constexpr (std::is_same_v<U, const char *> || std::is_same_v<U, char *>) {
        write_str(out, value ? std::string_view(value) : std::string_view("(null)"), spec);
    } else if constexpr (std::is_convertible_v<const U &, std::string_view>) {
        write_str(out, std::string_view(value), spec);
    } else if constexpr (std::is_pointer_v<U>) {
        // NOLINTNEXTLINE(cppcoreguidelines-pro-type-reinterpret-cast): printing the address
        out.printf("0x%08lx", static_cast<unsigned long>(reinterpret_cast<std::uintptr_t>(value)));
    } else {
        static_assert(has_format<U>::value, "unprobe: no formatting for this type; define "
                                            "unprobe_format(unprobe::Out &, const T &)");
    }
}

template <class T> Arg make_arg(const T &value) {
    if constexpr (std::is_array_v<T>) {
        // a char array (string literal): `value` points at its first element
        using E = std::remove_extent_t<T>;
        return Arg{static_cast<const void *>(&value),
                   [](Out &out, const void *arg, const Spec &spec) {
                       write_value(out, static_cast<const E *>(arg), spec);
                   }};
    } else if constexpr (std::is_volatile_v<T>) {
        // A volatile value (e.g. a counter an interrupt changes): read once, as volatile, into
        // a copy when it is formatted, like printf gets it.
        using U = std::remove_cv_t<T>;
        static_assert(std::is_scalar_v<U>, "unprobe: a volatile struct can't be copied for "
                                           "formatting; copy it into a plain one first");
        // NOLINTNEXTLINE(cppcoreguidelines-pro-type-const-cast): read back as volatile below
        return Arg{const_cast<const void *>(static_cast<const volatile void *>(&value)),
                   [](Out &out, const void *arg, const Spec &spec) {
                       const U copy = *static_cast<const volatile U *>(arg);
                       write_value(out, copy, spec);
                   }};
    } else {
        return Arg{static_cast<const void *>(&value),
                   [](Out &out, const void *arg, const Spec &spec) {
                       write_value(out, *static_cast<const T *>(arg), spec);
                   }};
    }
}

inline Spec parse_spec(const char *p, const char *end) {
    Spec s;
    if (p < end && *p == ':') {
        p++;
    }
    if (p < end && (*p == '<' || *p == '>')) {
        s.left = *p++ == '<';
    }
    if (p < end && *p == '#') {
        s.alt = true, p++;
    }
    if (p < end && *p == '0') {
        s.zero = true, p++;
    }
    if (p < end && *p >= '0' && *p <= '9') {
        s.width = 0;
        while (p < end && *p >= '0' && *p <= '9') {
            s.width = std::min((s.width * 10) + (*p++ - '0'), max_width);
        }
    }
    if (p < end && *p == '.') {
        p++;
        s.precision = 0;
        while (p < end && *p >= '0' && *p <= '9') {
            s.precision = std::min((s.precision * 10) + (*p++ - '0'), max_width);
        }
    }
    if (p < end) {
        s.type = *p;
    }
    return s;
}

inline void format_args(Out &out, const char *fmt, const Arg *args, std::size_t count) {
    std::size_t next = 0;
    const char *p = fmt;
    while (*p) {
        if (p[0] == '{' && p[1] == '{') {
            out.write("{", 1);
            p += 2;
        } else if (p[0] == '}' && p[1] == '}') {
            out.write("}", 1);
            p += 2;
        } else if (*p == '{') {
            const char *end = std::strchr(p, '}');
            if (!end) {
                out.write(p);
                return;
            }
            if (next < count) {
                args[next].write(out, args[next].value, parse_spec(p + 1, end));
                next++;
            } else {
                out.write("{?}", 3);
            }
            p = end + 1;
        } else {
            const char *text_end = p + 1;
            while (*text_end && *text_end != '{' && *text_end != '}') {
                text_end++;
            }
            out.write(p, static_cast<std::size_t>(text_end - p));
            p = text_end;
        }
    }
}

inline void write_message(unprobe_out_t *raw, const unprobe_record_t *r) {
    const auto *msg = static_cast<const Message *>(r->message);
    Out out(raw);
    format_args(out, msg->fmt, msg->args, msg->count);
}

} // namespace detail

// ----- logging -----------------------------------------------------------------------

template <class... A> inline void log(Level level, FormatString fmt, const A &...args) {
#if UNPROBE_ENABLED
    if (static_cast<int>(level) > UNPROBE_LEVEL) {
        return;
    }
    const detail::Arg list[sizeof...(A) + 1] = {detail::make_arg(args)...};
    const detail::Message msg{fmt.text, list, sizeof...(A)};
    const Record r{static_cast<int>(level), fmt.file, fmt.line, fmt.func,
                   detail::write_message,   &msg};
    unprobe_priv_log_record(&r);
#else
    (void)level;
    (void)fmt;
    ((void)&args, ...);
#endif
}

template <class... A> inline void error(FormatString fmt, const A &...args) {
    log(Level::Error, fmt, args...);
}
template <class... A> inline void warn(FormatString fmt, const A &...args) {
    log(Level::Warn, fmt, args...);
}
template <class... A> inline void info(FormatString fmt, const A &...args) {
    log(Level::Info, fmt, args...);
}
template <class... A> inline void debug(FormatString fmt, const A &...args) {
    log(Level::Debug, fmt, args...);
}
template <class... A> inline void trace(FormatString fmt, const A &...args) {
    log(Level::Trace, fmt, args...);
}

// Whether unprobe is on in this build. With it off, a block in `if constexpr (unprobe::enabled)`
// is dropped while compiling: nothing of it is run or linked.
inline constexpr bool enabled = UNPROBE_ENABLED != 0;

} // namespace unprobe

// The same calls as macros, for arguments with side effects or that cost time: with unprobe
// off the whole call is dropped, its arguments are not evaluated (like the C macros). They
// are still checked, so a typo shows up in every build.
//     UNPROBE_INFO("temperature {}", read_sensor());   // no read_sensor() in Release
#define UNPROBE_ERROR(...) UNPROBE_PRIV_CPP_LOG(error, __VA_ARGS__)
#define UNPROBE_WARN(...)  UNPROBE_PRIV_CPP_LOG(warn, __VA_ARGS__)
#define UNPROBE_INFO(...)  UNPROBE_PRIV_CPP_LOG(info, __VA_ARGS__)
#define UNPROBE_DEBUG(...) UNPROBE_PRIV_CPP_LOG(debug, __VA_ARGS__)
#define UNPROBE_TRACE(...) UNPROBE_PRIV_CPP_LOG(trace, __VA_ARGS__)
#define UNPROBE_PRIV_CPP_LOG(level, ...)                                                           \
    do {                                                                                           \
        if constexpr (::unprobe::enabled) {                                                        \
            ::unprobe::level(__VA_ARGS__);                                                         \
        }                                                                                          \
    } while (0)

namespace unprobe {

// Panics with a message and the source location; shown on the next boot as
// `[PANIC] sensor 3 not found at src/main.cpp:42`. With unprobe off: the SDK's panic().
template <class... A> [[noreturn]] inline void panic(FormatString fmt, const A &...args) {
#if UNPROBE_ENABLED && !UNPROBE_NO_PANIC_HANDLER
    const detail::Arg list[sizeof...(A) + 1] = {detail::make_arg(args)...};
    const detail::Message msg{fmt.text, list, sizeof...(A)};
    const Record r{0, fmt.file, fmt.line, fmt.func, detail::write_message, &msg};
    unprobe_priv_panic_record(&r);
#else
    ((void)&args, ...);
    ::panic("%s", fmt.text);
#endif
}

// ----- configuration -----------------------------------------------------------------

// Your own log format: void my_format(unprobe::Out &out, const unprobe::Record &r).
using FormatFn = void (*)(Out &, const Record &);

#if UNPROBE_ENABLED
namespace detail {
inline FormatFn cpp_format = nullptr;
inline void call_cpp_format(unprobe_out_t *raw, const unprobe_record_t *r) {
    // Read once: another core may be switching formats right now.
    const FormatFn format = __atomic_load_n(&cpp_format, __ATOMIC_RELAXED);
    if (format) {
        Out out(raw);
        format(out, *r);
    } else {
        unprobe_format_plain(raw, r);
    }
}
} // namespace detail
#endif

// unprobe::set_format(unprobe::detailed), or your own function:
//     unprobe::set_format([](unprobe::Out &out, const unprobe::Record &r) {
//         out.print("{} ms {} ", time_us_64() / 1000, unprobe::level_name(r.level));
//         out.message(r);
//     });
inline void set_format(FormatFn format) {
#if UNPROBE_ENABLED
    __atomic_store_n(&detail::cpp_format, format, __ATOMIC_RELAXED);
    unprobe_set_format(format ? detail::call_cpp_format : nullptr);
#else
    (void)format;
#endif
}
inline void set_format(unprobe_format_fn format) {
    unprobe_set_format(format);
}

// The built-in formats, for set_format.
inline constexpr unprobe_format_fn plain = unprobe_format_plain;
inline constexpr unprobe_format_fn detailed = unprobe_format_detailed;

inline void set_level(Level level) {
    unprobe_set_level(static_cast<int>(level));
}
inline const char *level_name(int level) {
    return unprobe_level_name(level);
}

using StackUsage = unprobe_stack_usage_t;

// How deep the main stack (core 0) has been so far; empty with unprobe off.
inline std::optional<StackUsage> stack_usage() {
    StackUsage s{};
    if (unprobe_stack_usage(&s)) {
        return s;
    }
    return std::nullopt;
}

// The same for core 1's stack, once core 1 runs (see unprobe_stack_usage_core1).
inline std::optional<StackUsage> stack_usage_core1() {
    StackUsage s{};
    if (unprobe_stack_usage_core1(&s)) {
        return s;
    }
    return std::nullopt;
}

// Only needed with NO_AUTO_INIT (unprobe starts itself before main otherwise).
inline void init() {
    unprobe_init();
}

// Reboots into BOOTSEL; see unprobe_reboot_to_bootsel.
[[noreturn]] inline void reboot_to_bootsel() {
    unprobe_reboot_to_bootsel();
}

} // namespace unprobe

#endif // UNPROBE_HPP
