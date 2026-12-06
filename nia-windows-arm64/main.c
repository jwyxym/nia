#include <stdint.h>
#include <stdio.h>

int32_t nia_add(int32_t a, int32_t b);

int main(void) {
	int32_t result = nia_add(20, 22);
	printf("C_NIA_RESULT: 20 + 22 = %d\n", (int)result);
	if (result != 42) {
		return 1;
	}
	puts("C_NIA_OK");
	return 0;
}
