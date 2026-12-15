extern void __cxa_finalize(void *);
__attribute__((visibility("hidden"))) void *__dso_handle = &__dso_handle;
__attribute__((visibility("hidden"), destructor)) static void __on_dlclose(void) { __cxa_finalize(&__dso_handle); }
