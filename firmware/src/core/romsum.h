/**
 * @file romsum.h
 * @brief Контрольная сумма ПЗУ (flash) по схеме PriborTL7 (ROM.c → ROMTest()).
 *
 * Сумма 16-битных слов, старший байт первым (word = b[a] << 8 | b[a+1]),
 * с адреса 0 по ROMSUM_ADDR − 1, по модулю 0x10000. Эталон лежит в последнем
 * слове flash (ROMSUM_ADDR, старший байт первым). Пустая flash = 0xFF.
 * Ту же сумму считает DDS Studio (crates/dds-egui/src/romsum.rs) и пишет
 * её в dds_fw.hex и dds_fw_csReal.bin.
 *
 * Чтение памяти — через функцию-читатель: на МК это ELPM (pgm_read_byte_far),
 * в тестах на ПК — массив. Без обращений к аппаратуре.
 */
#ifndef CORE_ROMSUM_H
#define CORE_ROMSUM_H

#include <stdbool.h>
#include <stdint.h>

/** Flash 1887ВЕ7Т: 128 КБ с адреса 0. */
#define ROMSUM_SIZE  0x20000UL
/** Адрес эталонного слова — последнее слово flash. */
#define ROMSUM_ADDR  (ROMSUM_SIZE - 2UL)

/** Байт памяти по адресу. */
typedef uint8_t (*romsum_read_fn)(uint32_t addr);

/** Сумма слов [from, to), from и to чётные. */
uint16_t romsum_words(romsum_read_fn read, uint32_t from, uint32_t to);

typedef struct {
    uint16_t current; /**< посчитанная сумма 0 … ROMSUM_ADDR − 1 */
    uint16_t stored;  /**< слово в ROMSUM_ADDR */
} romsum_t;

/**
 * Проверка ПЗУ, как ROMTest() в PriborTL7.
 * @return true, если посчитанная сумма совпала с эталоном.
 */
bool romsum_check(romsum_read_fn read, romsum_t *out);

#endif /* CORE_ROMSUM_H */
