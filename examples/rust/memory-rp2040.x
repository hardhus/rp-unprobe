MEMORY {
    /* The RP2040 boot ROM loads the first 256 bytes (boot2), which sets up the flash. */
    BOOT2 : ORIGIN = 0x10000000, LENGTH = 0x100
    /* The Pico W has 2 MiB of flash. */
    FLASH : ORIGIN = 0x10000100, LENGTH = 2048K - 0x100
    /* 256 KiB main SRAM (striped banks 0-3); banks 4 and 5 (4 KiB each) are not used here. */
    RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}
