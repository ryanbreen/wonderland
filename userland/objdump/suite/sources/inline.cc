// Functions within functions, for the reports that name the place of an instruction.
namespace shapes {
template <typename... T> struct Tuple {};

struct Box {
    int width, height;
    __attribute__((always_inline)) int area() const { return width * height; }
};

__attribute__((always_inline)) static inline int twice(const Box &box) {
    return box.area() * 2;
}

template <typename... T> __attribute__((noinline)) int measure(const Box &box, T... more) {
    int total = 0;
    const int all[] = {int(more)...};
    for (int n : all)
        total += n > 3 ? twice(box) : n;
    return total;
}

template int measure(const Box &, int, long, char);

template <typename T, typename U>
auto add(T a, U b) -> decltype(a + b) {
    return a + b;
}

template auto add(int, long) -> decltype(0 + 0L);

int take(Tuple<int, Box, Tuple<>>, Tuple<const char *> &&, void (*)(...)) {
    return 0;
}
} // namespace shapes

// Names of the standard library, without its headers.
extern "C" int library(int) __asm__("_ZNSs6appendEPKcm");
int library(int n) { return n; }
extern "C" int stream(int) __asm__("_ZStlsISt11char_traitsIcEERSt13basic_ostreamIcT_ES5_c");
int stream(int n) {
    auto more = [n](int m) { return n + m; };
    return more(2) * more(n);
}
