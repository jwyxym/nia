#include <stdint.h>
#include <stdio.h>
#include <stddef.h>

int32_t nia_add(int32_t a, int32_t b);
void nia_copy(uint8_t *dest, const uint8_t *source, size_t len);
void nia_move(uint8_t *dest, const uint8_t *source, size_t len);
void nia_fill(uint8_t *dest, uint8_t value, size_t len);

int main(void) {
	int32_t result = nia_add(20, 22);
	printf("C_NIA_RESULT: 20 + 22 = %d\n", (int)result);
	if (result != 42) {
		return 1;
	}
	uint8_t source[8192];
	uint8_t dest[8192];
	for (size_t i = 0; i < sizeof(source); ++i) {
		source[i] = (uint8_t)(i % 251);
	}
	nia_copy(dest, source, sizeof(source));
	for (size_t i = 0; i < sizeof(source); ++i) {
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
	puts("C_NIA_MEMORY_OK: copy, overlapping move, fill");
	puts("C_NIA_OK");
	return 0;
}
