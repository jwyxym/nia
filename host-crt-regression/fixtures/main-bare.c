#include <stdint.h>
#include <windows.h>

int32_t nia_add(int32_t a, int32_t b);
void nia_copy(uint8_t *dest, const uint8_t *source, size_t len);
void nia_move(uint8_t *dest, const uint8_t *source, size_t len);
void nia_fill(uint8_t *dest, uint8_t value, size_t len);

/* Static buffers keep this CRT-free entry independent of C stack helpers. */
static uint8_t source[8192], dest[8192];
void mainCRTStartup(void) {
	const char message[] = "C_NIA_BARE_OK: add, copy, overlapping move, fill\r\n";
	DWORD written = 0;
	if (nia_add(20, 22) != 42) { ExitProcess(1); }
	for (size_t i = 0; i < sizeof(source); ++i) { source[i] = (uint8_t)(i % 251); }
	nia_copy(dest, source, sizeof(source));
	for (size_t i = 0; i < sizeof(source); ++i) {
		if (dest[i] != source[i]) { ExitProcess(2); }
	}
	nia_move(dest + 7, dest, sizeof(dest) - 7);
	for (size_t i = 7; i < sizeof(dest); ++i) {
		if (dest[i] != source[i - 7]) { ExitProcess(3); }
	}
	nia_fill(dest, 0xA5, sizeof(dest));
	for (size_t i = 0; i < sizeof(dest); ++i) {
		if (dest[i] != 0xA5) { ExitProcess(4); }
	}
	if (!WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), message, (DWORD)(sizeof(message) - 1), &written, NULL)) { ExitProcess(5); }
	ExitProcess(0);
}
