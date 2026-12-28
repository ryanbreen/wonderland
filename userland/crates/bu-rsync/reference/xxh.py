"""Sums of chosen lengths by python3-xxhash, for tests/xxh.txt."""
import xxhash

DATA = bytes((n * 2654435761 & 0xFFFFFFFF) >> 13 & 0xFF for n in range(70000))
SEED = -559038737 & 0xFFFFFFFFFFFFFFFF
LENGTHS = [*range(0, 18), 31, 32, 33, 63, 64, 65, 127, 128, 129, 130, 160, 191, 239, 240, 241, 255, 256, 257, 512, 700,
           1023, 1024, 1025, 1087, 1088, 1089, 2047, 2048, 2049, 5000, 65536, 70000]
for n in LENGTHS:
    data = DATA[:n]
    print(n, *(kind(data, seed=seed).hexdigest() for seed in (0, SEED)
               for kind in (xxhash.xxh64, xxhash.xxh3_64, xxhash.xxh3_128)))
