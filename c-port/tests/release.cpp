// unprobe.hpp with unprobe off (a release build): every call still compiles, with the same
// arguments as with it on. `just test-cpp` compiles this file with UNPROBE_ENABLED=0, without
// optimization, and checks that the object doesn't refer to `never_called`: the macros and
// `if constexpr (unprobe::enabled)` drop their arguments while compiling.
#include <cstdint>
#include <string_view>

#include "unprobe.hpp"

extern "C" int never_called(); // not defined anywhere

namespace {
struct Point {
    int x;
    int y;
};
[[maybe_unused]] void unprobe_format(unprobe::Out &out, const Point &p) {
    out.print("({}, {})", p.x, p.y);
}
} // namespace

int main() {
    volatile int counter = 7;
    unprobe::error("e {}", 1);
    unprobe::warn("w {:#x}", 2U);
    unprobe::info("i {} {} {}", std::string_view("sv"), Point{1, 2}, counter);
    unprobe::debug("d {:.2}", 1.5);
    unprobe::trace("t");
    UNPROBE_ERROR("e {}", never_called());
    UNPROBE_WARN("w {}", never_called());
    UNPROBE_INFO("i {}", never_called());
    UNPROBE_DEBUG("d {}", never_called());
    UNPROBE_TRACE("t {}", never_called());
    if constexpr (unprobe::enabled) {
        unprobe::info("i {}", never_called());
    }
    static_assert(!unprobe::enabled);
    unprobe::set_level(unprobe::Level::Info);
    unprobe::set_format([](unprobe::Out &out, const unprobe::Record &r) { out.message(r); });
    unprobe::set_format(unprobe::detailed);
    if (auto s = unprobe::stack_usage()) {
        unprobe::info("stack {} of {}", s->used, s->size);
    }
    if (auto s = unprobe::stack_usage_core1()) {
        unprobe::info("core 1 stack {} of {}", s->used, s->size);
    }
    unprobe::init();
    if (counter == 0) {
        unprobe::reboot_to_bootsel();
    }
    unprobe::panic("p {}", 1);
}
