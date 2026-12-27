// The keyboard is Rust (ios/src/keys.rs): this makes its class known before iOS looks it up by name.
extern void fusion_keyboard_register(void);

__attribute__((constructor)) static void start(void) { fusion_keyboard_register(); }
