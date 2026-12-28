// Share to Fusion is Rust (ios/src/share.rs): this makes its class known before iOS looks it up by name.
extern void fusion_share_register(void);

__attribute__((constructor)) static void start(void) { fusion_share_register(); }
