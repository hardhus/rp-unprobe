/*
 * The USB log port: a CDC-ACM serial port on TinyUSB.
 *
 * TinyUSB runs in one interrupt at the lowest priority (the "worker"), like the SDK's own
 * stdio_usb: the USB interrupt and new log data only pend it, and the application's
 * interrupts can preempt it. Logging works the same from main, interrupts, the other core or
 * an RTOS task.
 *
 * Nothing is sent until a terminal opens the port (DTR), so nothing is lost.
 * Opening the port at 1200 baud reboots the board into BOOTSEL (`unprobe run` uses it).
 *
 * Two modes:
 * - default: unprobe owns USB (descriptors, tusb_config.h): one serial port.
 * - ATTACH: the application owns USB (its own descriptors and tusb_config.h, e.g. HID +
 *   the log port). The log port is CDC instance UNPROBE_CDC (default 0); put it first in
 *   the configuration descriptor so it gets the lowest interface number, which is how the
 *   CLI finds it. unprobe still runs tud_task() in the background; if the application
 *   calls tud_task() too, the two never run at the same time.
 */
#include "unprobe.h"

#if UNPROBE_ENABLED

#include "internal.h"

#include <string.h>

#include "hardware/irq.h"
#include "hardware/structs/usb.h"
#include "pico/sync.h"
#include "pico/time.h"
#include "pico/unique_id.h"
#include "tusb.h"

#if LIB_PICO_STDIO_USB
#error                                                                                             \
    "unprobe: this target also uses pico_stdio_usb, and both want the USB port. Remove pico_enable_stdio_usb(<target> 1): with unprobe, printf already goes over USB."
#endif

#ifndef UNPROBE_ATTACH
#define UNPROBE_ATTACH 0
#endif
#ifndef UNPROBE_CDC
#define UNPROBE_CDC 0
#endif
#if !defined(CFG_TUD_CDC) || CFG_TUD_CDC <= UNPROBE_CDC
#error                                                                                             \
    "unprobe: the log port needs a CDC instance: set CFG_TUD_CDC (at least UNPROBE_CDC + 1) in your tusb_config.h"
#endif

/* ----- descriptors (default mode) ----------------------------------------------------- */

#if !UNPROBE_ATTACH

#ifndef UNPROBE_VID
#define UNPROBE_VID 0xc0de
#endif
#ifndef UNPROBE_PID
#define UNPROBE_PID 0xcafe
#endif
#ifndef UNPROBE_MANUFACTURER
#define UNPROBE_MANUFACTURER "unprobe"
#endif
#ifndef UNPROBE_PRODUCT
#define UNPROBE_PRODUCT "unprobe console"
#endif

static const tusb_desc_device_t device_descriptor = {
    .bLength = sizeof(tusb_desc_device_t),
    .bDescriptorType = TUSB_DESC_DEVICE,
    .bcdUSB = 0x0200,
    /* composite with an interface association, like embassy-usb's default */
    .bDeviceClass = TUSB_CLASS_MISC,
    .bDeviceSubClass = MISC_SUBCLASS_COMMON,
    .bDeviceProtocol = MISC_PROTOCOL_IAD,
    .bMaxPacketSize0 = CFG_TUD_ENDPOINT0_SIZE,
    .idVendor = UNPROBE_VID,
    .idProduct = UNPROBE_PID,
    .bcdDevice = 0x0100,
    .iManufacturer = 1,
    .iProduct = 2,
    .iSerialNumber = 3,
    .bNumConfigurations = 1,
};

enum { ITF_CDC, ITF_CDC_DATA, ITF_COUNT };

#define EP_NOTIFY  0x81
#define EP_OUT     0x02
#define EP_IN      0x82
#define CONFIG_LEN (TUD_CONFIG_DESC_LEN + TUD_CDC_DESC_LEN)

// NOLINTBEGIN(bugprone-signed-bitwise): TinyUSB's descriptor macros shift signed values; not our
// code
static const uint8_t config_descriptor[] = {
    TUD_CONFIG_DESCRIPTOR(1, ITF_COUNT, 0, CONFIG_LEN, 0, 100),
    TUD_CDC_DESCRIPTOR(ITF_CDC, 0, EP_NOTIFY, 8, EP_OUT, EP_IN, CFG_TUD_CDC_EP_BUFSIZE),
};
// NOLINTEND(bugprone-signed-bitwise)

uint8_t const *tud_descriptor_device_cb(void) {
    return (uint8_t const *)&device_descriptor;
}

uint8_t const *tud_descriptor_configuration_cb(uint8_t index) {
    (void)index;
    return config_descriptor;
}

uint16_t const *tud_descriptor_string_cb(uint8_t index, uint16_t langid) {
    (void)langid;
    static uint16_t desc[33];
    char serial[(2 * PICO_UNIQUE_BOARD_ID_SIZE_BYTES) + 1];
    const char *s = NULL;
    size_t len = 0;
    switch (index) {
    case 0:
        desc[1] = 0x0409; /* English */
        len = 1;
        goto done;
    case 1:
        s = UNPROBE_MANUFACTURER;
        break;
    case 2:
        s = UNPROBE_PRODUCT;
        break;
    case 3:
        pico_get_unique_board_id_string(serial, sizeof serial);
        s = serial;
        break;
    default:
        return NULL;
    }
    len = strlen(s);
    if (len > 32) {
        len = 32;
    }
    for (size_t i = 0; i < len; i++) {
        desc[1 + i] = (uint8_t)s[i];
    }
done:
    desc[0] = (uint16_t)(((unsigned)TUSB_DESC_STRING << 8) | ((2 * len) + 2));
    return desc;
}

#endif /* !UNPROBE_ATTACH */

/* ----- 1200 baud touch ---------------------------------------------------------------- */

/* Opening the log port at 1200 baud reboots into BOOTSEL (`unprobe run`), at 2400 baud it
 * resets the board (`unprobe reset`). */
static void line_coding(uint8_t itf, uint32_t bit_rate) {
#if !UNPROBE_NO_BOOTSEL_TOUCH
    if (itf == UNPROBE_CDC && bit_rate == 1200) {
        unprobe_reboot_to_bootsel();
    }
    if (itf == UNPROBE_CDC && bit_rate == 2400) {
        unprobe_priv_reset();
    }
#else
    (void)itf;
    (void)bit_rate;
#endif
}

#if UNPROBE_ATTACH
/* The application may have its own callback: unprobe_enable links with
 * -Wl,--wrap=tud_cdc_line_coding_cb, so TinyUSB calls this one, which calls the
 * application's afterwards (if there is one). */
void __real_tud_cdc_line_coding_cb(uint8_t itf, cdc_line_coding_t const *coding)
    __attribute__((weak));

// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
void __wrap_tud_cdc_line_coding_cb(uint8_t itf, cdc_line_coding_t const *coding) {
    line_coding(itf, coding->bit_rate);
    if (__real_tud_cdc_line_coding_cb) {
        __real_tud_cdc_line_coding_cb(itf, coding);
    }
}
#else
void tud_cdc_line_coding_cb(uint8_t itf, cdc_line_coding_t const *coding) {
    line_coding(itf, coding->bit_rate);
}
#endif

/* ----- the worker --------------------------------------------------------------------- */

static uint8_t worker_irq;
static uint core;
static volatile bool started;
static repeating_timer_t timer;

/* The previous boot's crash report and what is left of it to send, after the first
 * `replay` bytes of the log (see unprobe_priv_usb_init). Only used by drain(). */
static const char *report;
static size_t report_left;
static size_t replay;

/* Sends the rest of the crash report, as far as TinyUSB has room. True once it is out. */
static bool send_report(void) {
    while (report_left > 0) {
        uint32_t room = tud_cdc_n_write_available(UNPROBE_CDC);
        if (room == 0) {
            return false;
        }
        uint32_t n = report_left < room ? (uint32_t)report_left : room;
        uint32_t written = tud_cdc_n_write(UNPROBE_CDC, report, n);
        report += written;
        report_left -= written;
        if (written < n) {
            return false;
        }
    }
    return true;
}

/* Sends what the log buffer holds, as far as TinyUSB has room. Only where tud_task() runs. */
static void drain(void) {
    if (!tud_cdc_n_connected(UNPROBE_CDC)) {
        return; /* wait for a terminal (DTR) */
    }
    uint8_t chunk[64];
    /* First the previous boot's unsent lines, then its report, then the log. */
    if (replay == 0 && report_left > 0 && !send_report()) {
        tud_cdc_n_write_flush(UNPROBE_CDC);
        return;
    }
    if (replay == 0) {
        unprobe_priv_log_flush_dropped();
    }
    for (;;) {
        uint32_t room = tud_cdc_n_write_available(UNPROBE_CDC);
        if (room == 0) {
            break;
        }
        size_t max = room < sizeof chunk ? room : sizeof chunk;
        if (replay > 0 && replay < max) {
            max = replay;
        }
        size_t n = unprobe_priv_log_peek(chunk, max);
        if (n == 0) {
            break;
        }
        uint32_t written = tud_cdc_n_write(UNPROBE_CDC, chunk, (uint32_t)n);
        unprobe_priv_log_consume(written);
        if (replay > 0) {
            replay -= written;
            if (replay == 0 && !send_report()) {
                break;
            }
        }
        if (written < n) {
            break;
        }
    }
    tud_cdc_n_write_flush(UNPROBE_CDC);
}

#if UNPROBE_ATTACH
/* The application may call tud_task() too (unprobe_enable links with
 * -Wl,--wrap=tud_task_ext): whoever comes second just skips, and the log is sent right
 * after each run. */
static critical_section_t task_lock;
static volatile bool task_busy;

void __real_tud_task_ext(uint32_t timeout_ms, bool in_isr);

// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
void __wrap_tud_task_ext(uint32_t timeout_ms, bool in_isr) {
    critical_section_enter_blocking(&task_lock);
    bool mine = !task_busy;
    task_busy = true;
    critical_section_exit(&task_lock);
    if (!mine) {
        return;
    }
    __real_tud_task_ext(timeout_ms, in_isr);
    drain();
    /* What this run did is visible before the other core can take its turn. */
    __dmb();
    task_busy = false;
}

static void worker(void) {
    tud_task_ext(0, false);
}
#else
static void worker(void) {
    tud_task();
    drain();
}
#endif

static void usb_irq(void) {
    irq_set_pending(worker_irq);
}

/* Catches what the USB interrupt doesn't: data logged from the other core, or a tud_task()
 * that was skipped while the application ran it. */
static bool tick(repeating_timer_t *timer) {
    (void)timer;
    if (UNPROBE_ATTACH || unprobe_priv_log_pending() || !irq_has_shared_handler(USBCTRL_IRQ)) {
        irq_set_pending(worker_irq);
    }
    return true;
}

/* A core reset (SYSRESETREQ) leaves the USB controller alone: its pull-up stays on, and
 * an optimized build sets USB up again so fast that the host never sees the device go.
 * It keeps talking to the old address and the port stops working ("device not
 * functioning"). Dropping the pull-up for a while first makes it a real unplug. */
void unprobe_priv_usb_detach(void) {
    if (!started) {
        return;
    }
    hw_clear_bits(&usb_hw->sie_ctrl, USB_SIE_CTRL_PULLUP_EN_BITS);
    busy_wait_us_32(20000);
}

void unprobe_priv_usb_kick(void) {
    if (started && get_core_num() == core) {
        irq_set_pending(worker_irq);
    }
}

void unprobe_priv_usb_init(const char *crash_report, size_t replay_bytes) {
    core = get_core_num();
    if (crash_report) {
        report = crash_report;
        report_left = strlen(crash_report);
        replay = replay_bytes;
    }
#if UNPROBE_ATTACH
    critical_section_init(&task_lock);
    /* Usually unprobe is first; a later tusb_init() from the application returns early. */
    if (!tud_inited()) {
        tusb_init();
    }
#else
    tusb_init();
    /* Keep unsent data in the TinyUSB buffer when the terminal closes the port; it is sent
     * when it opens again. */
    tud_cdc_configure_fifo_t fifo = {.rx_persistent = 0, .tx_persistent = 1};
    tud_cdc_configure_fifo(&fifo);
#endif

    worker_irq = (uint8_t)user_irq_claim_unused(true);
    irq_set_priority(worker_irq, PICO_LOWEST_IRQ_PRIORITY);
    irq_set_exclusive_handler(worker_irq, worker);
    irq_set_enabled(worker_irq, true);
    if (irq_has_shared_handler(USBCTRL_IRQ)) {
        irq_add_shared_handler(USBCTRL_IRQ, usb_irq, PICO_SHARED_IRQ_HANDLER_LOWEST_ORDER_PRIORITY);
    }
    /* 1 ms without the shared USB interrupt (then the timer drives TinyUSB), else 10 ms. */
    int64_t period = irq_has_shared_handler(USBCTRL_IRQ) && !UNPROBE_ATTACH ? 10000 : 1000;
    add_repeating_timer_us(-period, tick, NULL, &timer);
    started = true;
    irq_set_pending(worker_irq);
}

#endif /* UNPROBE_ENABLED */
