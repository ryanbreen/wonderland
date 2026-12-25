<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/factor.1. Do not edit it by hand. -->

# factor

Print prime factors.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/factor/suite).

## Examples

Print the prime factors of a number: 2 2 3 7.

```sh
factor 84
```

## Usage

```
factor [OPTION] [NUMBER]...
```

Read decimal integers from arguments or from whitespace-separated input. Each result starts with the number and lists its factors in increasing order. A number can have 64 KiB of digits. Longer ones are reported and skipped. An argument can start with spaces and a plus sign.

## Options

- **`-h`**, **`--exponents`**\
  Group repeated factors as powers.

## Notes

Factors below 3317044064679887385961981 are proven prime. A larger factor has passed the Miller-Rabin test to 13 bases and a strong Lucas test. No composite number is known to pass both.

Time grows with the square root of the second largest prime factor. A number with two prime factors of 20 or more digits takes a long time.

[Manual page](../../userland/man/pages/man1/factor.1) · [All commands](README.md)
