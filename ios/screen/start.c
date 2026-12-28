// The screen recording is Rust (ios/src/cast.rs): this makes its class known before iOS looks it up by name.
extern void fusion_screen_register(void);

__attribute__((constructor)) static void start(void) { fusion_screen_register(); }
