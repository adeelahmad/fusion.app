// The app is Rust (ios/src): this gives it Apple's speech recognition, whose API is for Swift only
// (../rust/voice/apple/Ear.swift), and starts it.
extern char *fusion_ear_languages(void);
extern char *fusion_ear_fetch(const char *language);
extern void *fusion_ear_open(const char *language);
extern void fusion_ear_add(void *ear, const float *samples, long count);
extern void fusion_ear_end(void *ear);
extern char *fusion_ear_words(void *ear);
extern void fusion_ear_close(void *ear);
extern void fusion_ear_free(char *text);

// (the order rust/voice/src/apple.rs has: Table)
struct ear {
  char *(*languages)(void);
  char *(*fetch)(const char *);
  void *(*open)(const char *);
  void (*add)(void *, const float *, long);
  void (*end)(void *);
  char *(*words)(void *);
  void (*close)(void *);
  void (*free)(char *);
};

extern void fusion_ear_use(const struct ear *ear);
extern void fusion_app_main(void);

int main(void) {
  static const struct ear ear = {
      fusion_ear_languages, fusion_ear_fetch, fusion_ear_open,  fusion_ear_add,
      fusion_ear_end,       fusion_ear_words, fusion_ear_close, fusion_ear_free,
  };
  fusion_ear_use(&ear);
  fusion_app_main();
  return 0;
}
