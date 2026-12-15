typedef struct { void (**preinit_array)(void); void (**init_array)(void); void (**fini_array)(void); } structors_array_t;
extern int main(int, char**, char**);
extern void __libc_init(void*, void (*)(void), int (*)(int, char**, char**), structors_array_t const*) __attribute__((noreturn));
__attribute__((visibility("hidden"))) void *__dso_handle = &__dso_handle;
__attribute__((used)) static void _start_main(void *raw) {
  static const structors_array_t array = {0, 0, 0};
  __libc_init(raw, 0, &main, &array);
}
#if defined(__aarch64__)
__asm__(".text\n.globl _start\n.type _start,%function\n_start:\n mov x0, sp\n b _start_main\n");
#elif defined(__x86_64__)
__asm__(".text\n.globl _start\n.type _start,@function\n_start:\n mov %rsp, %rdi\n and $-16, %rsp\n call _start_main\n hlt\n");
#endif
