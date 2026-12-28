// What app/*.swift calls in Rust (ios/src/quick.rs). Questions and answers are JSON (rust/phone/src/quick.rs).
#pragma once

/// Blocking, up to 24 seconds: never on the main thread. The answer goes back to fusion_free.
char *_Nonnull fusion_quick(const char *_Nullable question);
/// Add files: [{"at": path, "name": name}]. Blocking, as above; the files are copied first, so none is lost.
char *_Nonnull fusion_add(const char *_Nullable files);
/// Add a web page by its address. Blocking, as above.
char *_Nonnull fusion_add_page(const char *_Nullable address);
void fusion_free(char *_Nullable answer);
/// Open one of Fusion's own links on the screen; NULL starts a recording.
void fusion_show(const char *_Nullable link);
/// `begin`, `pause` (or go on) or `stop` a recording (ios/src/sound.rs). NULL: done; else why not, for fusion_free. On
/// the main thread.
char *_Nullable fusion_sound(const char *_Nonnull what);
