/* SPDX-License-Identifier: Apache-2.0 */
/*
 * The few C library functions the firmware links against (-nostdlib keeps
 * newlib out, and with it any chance of malloc or stdio sneaking in).
 * rpmsg-lite uses memcpy/memset/strncpy/memcmp; GCC may emit memcpy/memset
 * for struct copies.
 */
#include <stddef.h>
#include <stdint.h>

void *memcpy(void *dst, const void *src, size_t n)
{
	uint8_t *d = dst;
	const uint8_t *s = src;

	if ((((uintptr_t)d | (uintptr_t)s | n) & 3u) == 0) {
		uint32_t *dw = dst;
		const uint32_t *sw = src;

		for (n >>= 2; n; n--)
			*dw++ = *sw++;
		return dst;
	}
	while (n--)
		*d++ = *s++;
	return dst;
}

void *memset(void *dst, int c, size_t n)
{
	uint8_t *d = dst;

	while (n--)
		*d++ = (uint8_t)c;
	return dst;
}

int memcmp(const void *a, const void *b, size_t n)
{
	const uint8_t *x = a, *y = b;

	for (; n; n--, x++, y++)
		if (*x != *y)
			return *x < *y ? -1 : 1;
	return 0;
}

char *strncpy(char *dst, const char *src, size_t n)
{
	size_t i = 0;

	for (; i < n && src[i]; i++)
		dst[i] = src[i];
	for (; i < n; i++)
		dst[i] = 0;
	return dst;
}

size_t strlen(const char *s)
{
	size_t n = 0;

	while (s[n])
		n++;
	return n;
}

/* rpmsg-lite's bare-metal environment references these from
 * env_allocate_memory(), which the static API never calls. There is no heap:
 * if anything ever does call malloc, it gets NULL, which rpmsg-lite treats
 * as an error. */
void *malloc(size_t n)
{
	(void)n;
	return NULL;
}

void free(void *p)
{
	(void)p;
}
