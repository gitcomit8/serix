#include <stdint.h>
#include <string.h>
#include <stdio.h>
#include <stdlib.h>
typedef uint32_t __u32;
typedef uint16_t __u16;
typedef uint8_t __u8;
#define get_unaligned_be32(p) (((__u32)(p)[0]<<24)|((__u32)(p)[1]<<16)|((__u32)(p)[2]<<8)|(p)[3])
#define rol32(x, s) (((__u32)(x) << (s)) | ((__u32)(x) >> ((s) ? (32 - (s)) : 0)))
#define DELTA 0x9E3779B9

static void TEA_transform(__u32 buf[4], __u32 const in[])
{
	__u32	sum = 0;
	__u32	b0 = buf[0], b1 = buf[1];
	__u32	a = in[0], b = in[1], c = in[2], d = in[3];
	int	n = 16;

	do {
		sum += DELTA;
		b0 += ((b1 << 4)+a) ^ (b1+sum) ^ ((b1 >> 5)+b);
		b1 += ((b0 << 4)+c) ^ (b0+sum) ^ ((b0 >> 5)+d);
	} while (--n);

	buf[0] += b0;
	buf[1] += b1;
}

/* F, G and H are basic MD4 functions: selection, majority, parity */
#define F(x, y, z) ((z) ^ ((x) & ((y) ^ (z))))
#define G(x, y, z) (((x) & (y)) + (((x) ^ (y)) & (z)))
#define H(x, y, z) ((x) ^ (y) ^ (z))

/*
 * The generic round function.  The application is so specific that
 * we don't bother protecting all the arguments with parens, as is generally
 * good macro practice, in favor of extra legibility.
 * Rotation is separate from addition to prevent recomputation
 */
#define ROUND(f, a, b, c, d, x, s)	\
	(a += f(b, c, d) + x, a = rol32(a, s))
#define K1 0
#define K2 013240474631UL
#define K3 015666365641UL

/*
 * Basic cut-down MD4 transform.  Returns only 32 bits of result.
 */
static __u32 half_md4_transform(__u32 buf[4], __u32 const in[8])
{
	__u32 a = buf[0], b = buf[1], c = buf[2], d = buf[3];

	/* Round 1 */
	ROUND(F, a, b, c, d, in[0] + K1,  3);
	ROUND(F, d, a, b, c, in[1] + K1,  7);
	ROUND(F, c, d, a, b, in[2] + K1, 11);
	ROUND(F, b, c, d, a, in[3] + K1, 19);
	ROUND(F, a, b, c, d, in[4] + K1,  3);
	ROUND(F, d, a, b, c, in[5] + K1,  7);
	ROUND(F, c, d, a, b, in[6] + K1, 11);
	ROUND(F, b, c, d, a, in[7] + K1, 19);

	/* Round 2 */
	ROUND(G, a, b, c, d, in[1] + K2,  3);
	ROUND(G, d, a, b, c, in[3] + K2,  5);
	ROUND(G, c, d, a, b, in[5] + K2,  9);
	ROUND(G, b, c, d, a, in[7] + K2, 13);
	ROUND(G, a, b, c, d, in[0] + K2,  3);
	ROUND(G, d, a, b, c, in[2] + K2,  5);
	ROUND(G, c, d, a, b, in[4] + K2,  9);
	ROUND(G, b, c, d, a, in[6] + K2, 13);

	/* Round 3 */
	ROUND(H, a, b, c, d, in[3] + K3,  3);
	ROUND(H, d, a, b, c, in[7] + K3,  9);
	ROUND(H, c, d, a, b, in[2] + K3, 11);
	ROUND(H, b, c, d, a, in[6] + K3, 15);
	ROUND(H, a, b, c, d, in[1] + K3,  3);
	ROUND(H, d, a, b, c, in[5] + K3,  9);
	ROUND(H, c, d, a, b, in[0] + K3, 11);
	ROUND(H, b, c, d, a, in[4] + K3, 15);

	buf[0] += a;
	buf[1] += b;
	buf[2] += c;
	buf[3] += d;

	return buf[1]; /* "most hashed" word */
}
#undef ROUND
#undef K1
#undef K2
#undef K3
#undef F
#undef G
#undef H

/* The old legacy hash */
static __u32 dx_hack_hash_unsigned(const char *name, int len)
{
	__u32 hash, hash0 = 0x12a3fe2d, hash1 = 0x37abe8f9;
	const unsigned char *ucp = (const unsigned char *) name;

	while (len--) {
		hash = hash1 + (hash0 ^ (((int) *ucp++) * 7152373));

		if (hash & 0x80000000)
			hash -= 0x7fffffff;
		hash1 = hash0;
		hash0 = hash;
	}
	return hash0 << 1;
}

static __u32 dx_hack_hash_signed(const char *name, int len)
{
	__u32 hash, hash0 = 0x12a3fe2d, hash1 = 0x37abe8f9;
	const signed char *scp = (const signed char *) name;

	while (len--) {
		hash = hash1 + (hash0 ^ (((int) *scp++) * 7152373));

		if (hash & 0x80000000)
			hash -= 0x7fffffff;
		hash1 = hash0;
		hash0 = hash;
	}
	return hash0 << 1;
}

static void str2hashbuf_signed(const char *msg, int len, __u32 *buf, int num)
{
	__u32	pad, val;
	int	i;
	const signed char *scp = (const signed char *) msg;

	pad = (__u32)len | ((__u32)len << 8);
	pad |= pad << 16;

	if (len > num*4)
		len = num * 4;

	while (len >= 4) {
		val = ((__u32)scp[0] << 24) + ((__u32)scp[1] << 16) + ((__u32)scp[2] << 8) + scp[3];
		*buf++ = val;
		scp += 4;
		len -= 4;
		num--;
	}

	val = pad;

	for (i = 0; i < len; i++)
		val = scp[i] + (val << 8);

	if (--num >= 0)
		*buf++ = val;

	while (--num >= 0)
		*buf++ = pad;

}

static void str2hashbuf_unsigned(const char *msg, int len, __u32 *buf, int num)
{
	__u32	pad, val;
	int	i;
	const unsigned char *ucp = (const unsigned char *) msg;

	pad = (__u32)len | ((__u32)len << 8);
	pad |= pad << 16;

	if (len > num*4)
		len = num * 4;

	while (len >= 4) {
		val = get_unaligned_be32(ucp);
		*buf++ = val;
		ucp += 4;
		len -= 4;
		num--;
	}

	val = pad;

	for (i = 0; i < len; i++)
		val = ucp[i] + (val << 8);

	if (--num >= 0)
		*buf++ = val;

	while (--num >= 0)
		*buf++ = pad;

}
int main(int argc, char **argv) {
	__u32 buf[4];
	__u32 in[8];
	__u32 hash, minor_hash = 0;
	const char *p;
	int len;
	unsigned char sb[1024];
	FILE *f = fopen(argv[2], "rb");
	if (!f || fseek(f, 1024, SEEK_SET) || fread(sb, 1, 1024, f) != 1024) return 1;
	{
		int i, nonzero = 0;
		__u32 seed[4];
		for (i = 0; i < 4; i++)
			seed[i] = (__u32)sb[0xEC+i*4] | ((__u32)sb[0xEC+i*4+1]<<8) | ((__u32)sb[0xEC+i*4+2]<<16) | ((__u32)sb[0xEC+i*4+3]<<24);
		buf[0] = 0x67452301; buf[1] = 0xefcdab89; buf[2] = 0x98badcfe; buf[3] = 0x10325476;
		for (i = 0; i < 4; i++) if (seed[i]) { nonzero = 1; break; }
		if (nonzero) { buf[0] = seed[0]; buf[1] = seed[1]; buf[2] = seed[2]; buf[3] = seed[3]; }
	}
	/* mode:arg */
	const char *mode = argv[1];
	const char *arg = strchr(mode, ':');
	if (!arg) { printf("need mode:arg\n"); return 1; }
	arg++;
	{
		static unsigned char hexbuf[1024];
		int n = 0;
		const char *h = arg;
		if (strncmp(mode, "h", 1) == 0 || strncmp(mode, "t", 1) == 0 || strncmp(mode, "l", 1) == 0) {
			/* hex-encoded bytes (skip if mode starts with 'n' handled below) */
		}
		(void)n; (void)h; (void)hexbuf;
	}
	char m = mode[0];
	int use_unsigned = (mode[1] == 'u');
	if (m == 'n') {
		p = arg; len = strlen(p);
	} else {
		static unsigned char hexbuf[1024];
		int n = 0;
		const char *h = arg;
		while (h[0] && h[1] && n < 1024) {
			int c1 = h[0], c2 = h[1];
			int hi = c1 >= 'a' ? c1-'a'+10 : c1-'0';
			int lo = c2 >= 'a' ? c2-'a'+10 : c2-'0';
			hexbuf[n++] = (hi<<4)|lo;
			h += 2;
		}
		p = (const char *)hexbuf;
		len = n;
	}
	if (m == 'l') {
		hash = use_unsigned ? dx_hack_hash_unsigned(p, len) : dx_hack_hash_signed(p, len);
		minor_hash = 0;
	} else if (m == 't') {
		while (len > 0) {
			if (use_unsigned) str2hashbuf_unsigned(p, len, in, 4);
			else str2hashbuf_signed(p, len, in, 4);
			TEA_transform(buf, in);
			len -= 16; p += 16;
		}
		hash = buf[0]; minor_hash = buf[1];
	} else { /* half_md4 */
		while (len > 0) {
			if (use_unsigned) str2hashbuf_unsigned(p, len, in, 8);
			else str2hashbuf_signed(p, len, in, 8);
			half_md4_transform(buf, in);
			len -= 32; p += 32;
		}
		minor_hash = buf[2];
		hash = buf[1];
	}
	hash = hash & ~1;
	if (hash == (0x7FFFFFFFUL << 1)) hash = (0x7FFFFFFFUL - 1) << 1;
	printf("%08x-%08x\n", hash, minor_hash);
	return 0;
}
