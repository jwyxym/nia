#include <stdint.h>
#include <windows.h>

int32_t nia_add(int32_t a, int32_t b);

/* No CRT: use the Windows loader entry and Win32 output/exit directly. */
void mainCRTStartup(void) {
	int32_t result = nia_add(20, 22);
	const char message[] = "C_NIA_BARE_OK: 20 + 22 = 42\r\n";
	DWORD written = 0;
	if (result != 42) {
		ExitProcess(1);
	}
	if (!WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), message, (DWORD)(sizeof(message) - 1), &written, NULL)) {
		ExitProcess(2);
	}
	ExitProcess(0);
}
