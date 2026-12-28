extern int puts(const char *);
extern int missing_weak(void) __attribute__((weak));
static int values[200];
int *pointers[200] = {
#define P(n) &values[n],
#define T(n) P(n) P(n+1) P(n+2) P(n+3) P(n+4) P(n+5) P(n+6) P(n+7) P(n+8) P(n+9)
  T(0) T(10) T(20) T(30) T(40) T(50) T(60) T(70) T(80) T(90) T(100) T(130) T(150)
};
void *imports[] = { (void *)puts, (char *)puts + 4, (void *)missing_weak };
long raw_syscall(void) {
  register long x8 __asm__("x8") = 172, x0 __asm__("x0");
  void *tp;
  __asm__ volatile("svc #0" : "=r"(x0) : "r"(x8));
  __asm__ volatile("mrs %0, tpidr_el0" : "=r"(tp));
  puts("hi");
  return x0 + (long)tp;
}
