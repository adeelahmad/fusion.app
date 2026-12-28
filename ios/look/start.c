// Search in Fusion is Rust (ios/src/look.rs): this makes its class known before iOS looks it up by name.
extern void fusion_look_register(void);

__attribute__((constructor)) static void start(void) { fusion_look_register(); }
