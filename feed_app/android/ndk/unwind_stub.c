/* Stub unwinder: the app is built with panic=abort, so nothing unwinds; backtraces are empty. */
typedef int _Unwind_Reason_Code;
struct _Unwind_Context; struct _Unwind_Exception;
typedef unsigned long _Unwind_Ptr; typedef unsigned long _Unwind_Word;
extern void abort(void) __attribute__((noreturn));
_Unwind_Reason_Code _Unwind_Backtrace(void *f, void *a) { (void)f; (void)a; return 5; }
_Unwind_Ptr _Unwind_GetIP(struct _Unwind_Context *c) { (void)c; return 0; }
_Unwind_Ptr _Unwind_GetIPInfo(struct _Unwind_Context *c, int *b) { (void)c; if (b) *b = 0; return 0; }
_Unwind_Word _Unwind_GetCFA(struct _Unwind_Context *c) { (void)c; return 0; }
void *_Unwind_FindEnclosingFunction(void *pc) { (void)pc; return 0; }
_Unwind_Word _Unwind_GetGR(struct _Unwind_Context *c, int i) { (void)c; (void)i; return 0; }
void _Unwind_SetGR(struct _Unwind_Context *c, int i, _Unwind_Word v) { (void)c; (void)i; (void)v; }
void _Unwind_SetIP(struct _Unwind_Context *c, _Unwind_Ptr v) { (void)c; (void)v; }
_Unwind_Ptr _Unwind_GetLanguageSpecificData(struct _Unwind_Context *c) { (void)c; return 0; }
_Unwind_Ptr _Unwind_GetRegionStart(struct _Unwind_Context *c) { (void)c; return 0; }
_Unwind_Ptr _Unwind_GetDataRelBase(struct _Unwind_Context *c) { (void)c; return 0; }
_Unwind_Ptr _Unwind_GetTextRelBase(struct _Unwind_Context *c) { (void)c; return 0; }
_Unwind_Reason_Code _Unwind_RaiseException(struct _Unwind_Exception *e) { (void)e; abort(); }
void _Unwind_Resume(struct _Unwind_Exception *e) { (void)e; abort(); }
void _Unwind_DeleteException(struct _Unwind_Exception *e) { (void)e; }
