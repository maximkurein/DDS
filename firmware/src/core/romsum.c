/**
 * @file romsum.c
 * @brief Контрольная сумма ПЗУ по схеме PriborTL7 (см. romsum.h).
 */
#include "core/romsum.h"

uint16_t romsum_words(romsum_read_fn read, uint32_t from, uint32_t to)
{
    uint16_t sum = 0;
    for (uint32_t a = from; a < to; a += 2u) {
        const uint16_t word = (uint16_t)(((uint16_t)read(a) << 8) | read(a + 1u));
        sum = (uint16_t)(sum + word);
    }
    return sum;
}

bool romsum_check(romsum_read_fn read, romsum_t *out)
{
    romsum_t r;
    r.current = romsum_words(read, 0u, ROMSUM_ADDR);
    r.stored = (uint16_t)(((uint16_t)read(ROMSUM_ADDR) << 8) | read(ROMSUM_ADDR + 1u));
    if (out) {
        *out = r;
    }
    return r.current == r.stored;
}
