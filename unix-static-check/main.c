#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

int32_t nia_add(int32_t a, int32_t b);
void nia_copy(uint8_t *dest, const uint8_t *source, size_t len);
void nia_move(uint8_t *dest, const uint8_t *source, size_t len);
void nia_fill(uint8_t *dest, uint8_t value, size_t len);
void nia_zero(uint8_t *dest, size_t len);

int main(void) {
	uint8_t source[8192], dest[8192];
	if (nia_add(20, 22) != 42) { return 1; }
	for (size_t i = 0; i < sizeof(source); ++i) { source[i] = (uint8_t)(i % 251); }
	nia_copy(dest, source, sizeof(source));
	for (size_t i = 0; i < sizeof(dest); ++i) {
		if (dest[i] != source[i]) { return 2; }
	}
	nia_move(dest + 7, dest, sizeof(dest) - 7);
	for (size_t i = 7; i < sizeof(dest); ++i) {
		if (dest[i] != source[i - 7]) { return 3; }
	}
	nia_fill(dest, 0xA5, sizeof(dest));
	for (size_t i = 0; i < sizeof(dest); ++i) {
		if (dest[i] != 0xA5) { return 4; }
	}
	nia_zero(dest, sizeof(dest));
	for (size_t i = 0; i < sizeof(dest); ++i) {
		if (dest[i] != 0) { return 5; }
	}
	puts("UNIX_NIA_OK: add, 8192-byte copy, overlapping move, fill, zero");
	return 0;
}
