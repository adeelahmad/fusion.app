/* Stand-in <stdio.h> for type-checking a Windows build on Linux with no Windows SDK or MinGW headers:
   whisper.cpp's headers (bindgen, for whisper-rs-sys) want only FILE, as a pointer (ggml_fopen). The
   name is MinGW's; the layout isn't needed (nothing is linked). */
#ifndef PYTTS_WINCHECK_STDIO_H
#define PYTTS_WINCHECK_STDIO_H
typedef struct _iobuf FILE;
#endif
