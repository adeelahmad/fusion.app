/* Puts a signed Fusion.app on an iPhone or iPad over its cable, and says whether the phone then lists it (make
   iphone-cable). For a device Xcode can't connect to ("The tunnel connection failed"): this is the older way, over usbmux
   to the device's own installation service, with the MobileDevice framework that macOS has. A development tool: it's
   never part of Fusion.

     cable <device's id> <Fusion.app> <bundle id>     installs, then looks
     cable <device's id> - <bundle id>                only looks

   Answers 0 only when the device's own list has the app, installed and not a placeholder. */
#include <CoreFoundation/CoreFoundation.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef void *Device;
struct Notice { Device device; unsigned what; };
typedef int (*Call)(Device);
typedef int (*Send)(int, Device, CFTypeRef, CFDictionaryRef, void *, void *);
typedef int (*Look)(Device, CFDictionaryRef, CFDictionaryRef *);

static Call connect_, valid, session, end, leave, kind;
static Send copy, install, removeApp;
static Look look;
static CFStringRef (*idOf)(Device);
static CFStringRef (*words)(int);
static CFStringRef wanted, bundle;
static const char *app;
static int answer = 2;

static void print(CFStringRef s) {
  char b[2000];
  if (s && CFStringGetCString(s, b, sizeof b, kCFStringEncodingUTF8)) { puts(b); fflush(stdout); }
}

static int said(const char *step, int error) {
  if (!error) return 0;
  CFStringRef why = words ? words(error) : NULL;
  print(CFStringCreateWithFormat(NULL, NULL, CFSTR("%s failed (0x%x): %@"), step, error, why ? why : CFSTR("no reason given")));
  return error;
}

/* what the device says as it installs: only its errors */
static void progress(CFDictionaryRef d, void *x) {
  CFTypeRef e = CFDictionaryGetValue(d, CFSTR("ErrorDescription"));
  (void)x;
  if (e) print(CFStringCreateWithFormat(NULL, NULL, CFSTR("The device says: %@"), e));
}

static int opened(Device d) {
  int e = said("Connecting", connect_(d));
  if (!e) e = said("Pairing (unlock the device and tap Trust)", valid(d));
  return e ? e : said("Starting a session", session(d));
}

static void closed(Device d) { end(d); leave(d); }

static int again(Device d) { closed(d); return opened(d); }

/* 0: not there, 1: an unfinished install's placeholder, 2: installed */
static int listed(Device d) {
  const void *k[] = {CFSTR("ApplicationType"), CFSTR("ShowPlaceholders"), CFSTR("ShowLaunchProhibitedApps")};
  const void *v[] = {CFSTR("Any"), kCFBooleanTrue, kCFBooleanTrue};
  CFDictionaryRef how = CFDictionaryCreate(NULL, k, v, 3, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
  CFDictionaryRef all = NULL;
  if (said("Reading the device's apps", look(d, how, &all)) || !all) return -1;
  CFDictionaryRef one = CFDictionaryGetValue(all, bundle);
  if (!one) return 0;
  return CFDictionaryGetValue(one, CFSTR("IsPlaceholder")) == kCFBooleanTrue ? 1 : 2;
}

static int put(Device d) {
  const void *k = CFSTR("PackageType"), *v = CFSTR("Developer");
  CFDictionaryRef how = CFDictionaryCreate(NULL, &k, &v, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
  CFURLRef from = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)app, (CFIndex)strlen(app), true);
  /* a placeholder stops the next install ("internal API error"). iOS leaves one when an install breaks off, but also when
     it offloads an app and keeps its data, so it goes only when the person says so. An installed app is never removed */
  if (listed(d) == 1) {
    if (!getenv("CLEAR")) {
      puts("The device has a Fusion that isn't complete: an install that broke off, or an app that iOS offloaded.\n"
           "If it was offloaded, tap its icon on the device first: removing it also deletes what it hasn't sent yet.\n"
           "To remove it and install again: make iphone-cable CLEAR=1");
      return 1;
    }
    puts("Clearing an install that never finished.");
    if (said("Clearing it", removeApp(0, d, bundle, NULL, progress, NULL)) || again(d)) return 1;
  }
  puts("Copying Fusion to the device.");
  if (said("Copying", copy(0, d, from, how, progress, NULL)) || again(d)) return 1;
  puts("Installing it.");
  return said("Installing", install(0, d, from, how, progress, NULL)) || again(d);
}

static void found(struct Notice *n, void *x) {
  (void)x;
  if (n->what != 1 || kind(n->device) != 1 || !CFEqual(idOf(n->device), wanted)) return;
  answer = 1;
  if (!opened(n->device)) {
    if (!app || !put(n->device)) {
      int there = listed(n->device);
      puts(there == 2 ? "The device lists Fusion as installed." : there == 1 ? "The device has only an unfinished install of Fusion."
                                                                          : "The device doesn't list Fusion.");
      answer = there == 2 ? 0 : 1;
    }
    closed(n->device);
  }
  CFRunLoopStop(CFRunLoopGetCurrent());
}

int main(int count, char **given) {
  if (count != 4) { fputs("cable <device's id> <Fusion.app, or -> <bundle id>\n", stderr); return 2; }
  void *h = dlopen("/System/Library/PrivateFrameworks/MobileDevice.framework/MobileDevice", RTLD_NOW);
  int (*subscribe)(void *, int, int, void *, void **) = h ? dlsym(h, "AMDeviceNotificationSubscribe") : NULL;
  if (!h || !subscribe || !(connect_ = dlsym(h, "AMDeviceConnect")) || !(valid = dlsym(h, "AMDeviceValidatePairing")) ||
      !(session = dlsym(h, "AMDeviceStartSession")) || !(end = dlsym(h, "AMDeviceStopSession")) ||
      !(leave = dlsym(h, "AMDeviceDisconnect")) || !(kind = dlsym(h, "AMDeviceGetInterfaceType")) ||
      !(copy = dlsym(h, "AMDeviceSecureTransferPath")) || !(install = dlsym(h, "AMDeviceSecureInstallApplication")) ||
      !(removeApp = dlsym(h, "AMDeviceSecureUninstallApplication")) || !(look = dlsym(h, "AMDeviceLookupApplications")) ||
      !(idOf = dlsym(h, "AMDeviceCopyDeviceIdentifier"))) {
    fputs("This macOS has no MobileDevice framework that this can use.\n", stderr);
    return 2;
  }
  words = dlsym(h, "AMDCopyErrorText");
  wanted = CFStringCreateWithCString(NULL, given[1], kCFStringEncodingUTF8);
  app = strcmp(given[2], "-") ? given[2] : NULL;
  bundle = CFStringCreateWithCString(NULL, given[3], kCFStringEncodingUTF8);
  void *token;
  if (said("Watching for devices", subscribe(found, 0, 0, NULL, &token))) return 2;
  CFRunLoopRunInMode(kCFRunLoopDefaultMode, 20, false);
  if (answer == 2) puts("That device isn't on a cable. Plug it in, unlock it, tap Trust, then run this again.");
  return answer;
}
