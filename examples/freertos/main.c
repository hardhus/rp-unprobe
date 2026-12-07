#include <assert.h>
#include <stdio.h>

#include "FreeRTOS.h"
#include "pico/stdlib.h"
#include "task.h"
#include "unprobe.h"

/* FreeRTOS hooks: they end up in the unprobe report like any other panic. */
void vApplicationStackOverflowHook(TaskHandle_t task, char *name) {
    (void)task;
    unprobe_panic("stack overflow in task '%s' (found by FreeRTOS)", name);
}

void vApplicationMallocFailedHook(void) {
    unprobe_panic("FreeRTOS heap exhausted (configTOTAL_HEAP_SIZE)");
}

#ifdef CRASH
static int recurse(int n) {
    volatile char buf[64];
    buf[0] = (char)n;
    return recurse(n + 1) + buf[0];
}

static void crash(void) {
    unprobe_warn("crashing on purpose (CRASH=%d) in task '%s'", CRASH, pcTaskGetName(NULL));
    switch (CRASH) {
    case 1:
        unprobe_info("%d", recurse(0));
        break; /* task stack overflow */
    case 2:
        configASSERT(xTaskGetTickCount() == 0);
        break;
    case 3:
        unprobe_panic("sensor %d not found", 3);
    }
}
#endif

static void worker(void *arg) {
    (void)arg;
    for (int i = 0;; i++) {
        unprobe_info("worker: tick %d", i);
#ifdef CRASH
        if (i == 3) {
            crash();
        }
#endif
        vTaskDelay(pdMS_TO_TICKS(700));
    }
}

static void monitor(void *arg) {
    (void)arg;
    for (;;) {
        vTaskDelay(pdMS_TO_TICKS(1500));
        printf("monitor: %lu tasks, worker stack left %lu words\n",
               (unsigned long)uxTaskGetNumberOfTasks(),
               (unsigned long)uxTaskGetStackHighWaterMark(xTaskGetHandle("worker")));
    }
}

int main(void) {
    unprobe_info("hello from FreeRTOS");
    unprobe_stack_usage_t s;
    if (unprobe_stack_usage(&s)) {
        unprobe_debug("main stack before the scheduler: %u of %u bytes", (unsigned)s.used,
                      (unsigned)s.size);
    }
    xTaskCreate(worker, "worker", 512, NULL, tskIDLE_PRIORITY + 2, NULL);
    xTaskCreate(monitor, "monitor", 512, NULL, tskIDLE_PRIORITY + 1, NULL);
    vTaskStartScheduler();
    unprobe_panic("the scheduler returned");
}
