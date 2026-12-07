// The size program in C++ (see ../README.md): built without rp-unprobe (`size_cpp_none`) and
// with each feature, with unprobe.hpp's `{}` formatting. It uses what a typical program uses:
// settings at start, logging, the stack usage. In a release build every variant must be
// byte-for-byte the same as the one without rp-unprobe.
#include "pico/stdlib.h"

#if WITH_UNPROBE
#include "unprobe.hpp"
#else
#include <cstddef>
#include <optional>
// What unprobe.hpp is with unprobe off: nothing.
namespace unprobe {
enum class Level { Info = 3 };
struct StackUsage {
    std::size_t used;
    std::size_t size;
};
template <class... A> inline void info(const char * /*fmt*/, const A &.../*args*/) {}
template <class... A> inline void warn(const char * /*fmt*/, const A &.../*args*/) {}
inline void set_level(Level /*level*/) {}
template <class F> inline void set_format(F /*format*/) {}
inline std::optional<StackUsage> stack_usage() {
    return std::nullopt;
}
struct Out {
    template <class... A> void print(const char * /*fmt*/, const A &.../*args*/) {}
};
struct Record {};
} // namespace unprobe
#define UNPROBE_DEBUG(...) ((void)0)
#endif

int main() {
    unprobe::set_level(unprobe::Level::Info);
    unprobe::set_format([](unprobe::Out &out, const unprobe::Record & /*r*/) { out.print("> "); });
    for (unsigned i = 0;; i++) {
        unprobe::info("tick {}", i);
        // A side effect in an argument: with the macro, none of it in release.
        UNPROBE_DEBUG("at {} us", time_us_64());
        if (i % 10 == 0) {
            if (auto s = unprobe::stack_usage()) {
                unprobe::warn("{} ticks, stack {} of {} bytes", i, s->used, s->size);
            }
        }
        sleep_ms(500);
    }
}
