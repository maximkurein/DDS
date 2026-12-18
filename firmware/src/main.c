/**
 * @file main.c
 * @brief Прошивка контроллера D2 (1887ВЕ7Т) синтезатора DDS 48–52 МГц.
 *
 * Сборка — под ATmega128 (-mmcu=atmega128), программирование — профилем
 * 1887ВЕ7Т (tools/avrdude/1887ve7t.conf). См. README.md.
 */
#include <avr/interrupt.h>
#include <avr/io.h>
#include <avr/pgmspace.h>
#include <avr/wdt.h>
#include <stdint.h>

#include "app/app.h"
#include "app/remote.h"
#include "core/romsum.h"
#include "dds_config.h"
#include "drivers/board.h"
#include "drivers/osccal.h"
#include "drivers/spi.h"
#include "drivers/systick.h"
#include "drivers/uart.h"
#include "drivers/uart_log.h"
#include "fw_version.h"

/** Причина последнего сброса (копия MCUCSR до очистки). */
static uint8_t s_reset_cause __attribute__((section(".noinit")));

/*
 * Выполняется до инициализации .data/.bss (секция .init3): сохраняем флаги
 * сброса и выключаем сторожевой таймер, если он остался включён.
 * Бит JTD (MCUCSR.7) не трогаем: JTAG должен оставаться включённым.
 */
void early_init(void) __attribute__((naked, used, section(".init3")));
void early_init(void)
{
    s_reset_cause = MCUCSR;
    MCUCSR = (uint8_t)(MCUCSR & ~(_BV(JTRF) | _BV(WDRF) | _BV(BORF) | _BV(EXTRF) | _BV(PORF)));
    wdt_disable();
}

/** Байт flash по 32-битному адресу (ELPM: вся flash 128 КБ). */
static uint8_t rom_read(uint32_t addr)
{
#if DDS_WDT
    if ((addr & 0x0FFFu) == 0u) {
        wdt_reset();
    }
#endif
    return pgm_read_byte_far(addr);
}

/** Результат проверки ПЗУ при старте: 1 — КС совпала (как F_TEST_OK в PriborTL7). */
uint8_t g_rom_ok;
romsum_t g_romsum;

int main(void)
{
    uint8_t cal;

    board_init();
    const osccal_result_t cal_res = osccal_apply_from_eeprom(&cal);
#if DDS_REMOTE || DDS_LOG
    uart_init();          /* после OSCCAL: от него зависит точность скорости UART */
#endif
    uart_log_init();
    systick_init();
    spi_init();
    /* Проверка ПЗУ, как ROMTest() в PriborTL7: сумма слов 0x00000…0x1FFFD
     * против эталона в 0x1FFFE (его пишет DDS Studio). Ошибка КС не
     * останавливает прибор — только сообщение и g_rom_ok = 0. До включения
     * сторожа: проход по 128 КБ занимает доли секунды. */
    g_rom_ok = romsum_check(rom_read, &g_romsum) ? 1u : 0u;
#if DDS_WDT
    wdt_enable(DDS_WDT_TIMEOUT);
#endif
    sei();

    LOG("\r\nDDS 48-52 MHz, fw " DDS_FW_VERSION "\r\n");
    LOG("[boot] MCUCSR=0x%02X OSCCAL=0x%02X (%s)\r\n", s_reset_cause, cal,
        cal_res == OSCCAL_APPLIED ? "EEPROM" : "8 MHz calibration missing; run 'osccal' target");
    LOG("[rom] sum=%04X stored=%04X %s\r\n", g_romsum.current, g_romsum.stored,
        g_rom_ok ? "OK" : "MISMATCH (flash dds_fw_csReal.bin)");
    (void)cal_res;
    (void)cal;

    app_init();
#if DDS_REMOTE
    remote_init();
#endif
    for (;;) {
#if DDS_WDT
        wdt_reset();
#endif
        app_poll();
#if DDS_REMOTE
        remote_poll();
#endif
    }
}
