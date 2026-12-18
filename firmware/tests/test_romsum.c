/** КС ПЗУ: сумма слов старшим байтом вперёд, эталон в последнем слове (как PriborTL7). */
#include <stdint.h>
#include <string.h>

#include "core/romsum.h"
#include "unit.h"

static uint8_t s_rom[ROMSUM_SIZE];

static uint8_t rd(uint32_t a)
{
    return s_rom[a];
}

void test_romsum(void)
{
    memset(s_rom, 0xFF, sizeof s_rom);

    /* Порядок байт: слово 0x1234 + 0x0001. */
    s_rom[0] = 0x12; s_rom[1] = 0x34; s_rom[2] = 0x00; s_rom[3] = 0x01;
    CHECK_EQ_U64(romsum_words(rd, 0u, 4u), 0x1235u);

    /* Пустая flash: 65535 слов 0xFFFF → (−65535) mod 2^16 = 0x0001. */
    memset(s_rom, 0xFF, sizeof s_rom);
    CHECK_EQ_U64(romsum_words(rd, 0u, ROMSUM_ADDR), 0x0001u);

    /* Программа + реальная КС в конце (как dds_fw_csReal.bin) → проверка проходит. */
    s_rom[0] = 0x0C; s_rom[1] = 0x94; s_rom[2] = 0x27; s_rom[3] = 0x01;
    romsum_t r;
    const uint16_t sum = romsum_words(rd, 0u, ROMSUM_ADDR);
    s_rom[ROMSUM_ADDR] = (uint8_t)(sum >> 8);
    s_rom[ROMSUM_ADDR + 1u] = (uint8_t)sum;
    CHECK(romsum_check(rd, &r));
    CHECK_EQ_U64(r.current, sum);
    CHECK_EQ_U64(r.stored, sum);

    /* Испорченный байт программы → ошибка КС; эталон в сумму не входит. */
    s_rom[100] = 0x00;
    CHECK(!romsum_check(rd, &r));
    CHECK_EQ_U64(r.stored, sum);
    CHECK(romsum_check(rd, NULL) == false);
}
