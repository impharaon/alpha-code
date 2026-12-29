// The hands of a test on a real window. It is loaded into the program under test before that program starts
// (`DYLD_INSERT_LIBRARIES`, see `screen.rs`) and does what a user or an input method would: it posts mouse,
// wheel and key events to the application's own queue and speaks to the text input client of a window. One
// JSON object per line comes in on a socket of the test, one goes back.
//
// Nothing here asks the operating system for a permission. An event posted inside a program needs none, and
// the calls that could show a prompt are answered here instead, for the whole program: see `refusals`.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreAudio/CoreAudio.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#import <Security/Security.h>
#import <UserNotifications/UserNotifications.h>
#import <dlfcn.h>
#import <objc/runtime.h>
#import <sys/socket.h>
#import <sys/un.h>

static NSMutableArray<NSString *> *asked;
static NSUInteger activations;
/// Set for a program that is to reach no other computer, nor this one: `CODEPUPPY_WINDOW_OFFLINE`.
static BOOL offline;

// ── what must not reach the operating system ────────────────────────────────────────────────

static void note(NSString *what) {
  @synchronized(asked) {
    [asked addObject:what];
  }
}

static OSStatus refuse_copy(CFDictionaryRef query, CFTypeRef *result) {
  note(@"SecItemCopyMatching");
  return errSecInteractionNotAllowed;
}
static OSStatus refuse_add(CFDictionaryRef attributes, CFTypeRef *result) {
  note(@"SecItemAdd");
  return errSecInteractionNotAllowed;
}
static OSStatus refuse_update(CFDictionaryRef query, CFDictionaryRef attributes) {
  note(@"SecItemUpdate");
  return errSecInteractionNotAllowed;
}
static OSStatus refuse_delete(CFDictionaryRef query) {
  note(@"SecItemDelete");
  return errSecInteractionNotAllowed;
}
static bool refuse_capture(void) {
  note(@"CGRequestScreenCaptureAccess");
  return false;
}
static Boolean refuse_trust(CFDictionaryRef options) {
  note(@"AXIsProcessTrustedWithOptions");
  return false;
}
static int refuse_connect(int from, const struct sockaddr *to, socklen_t length) {
  if (!offline || to->sa_family == AF_UNIX) return connect(from, to, length);
  errno = ENETUNREACH;
  return -1;
}

typedef struct {
  const void *replacement;
  const void *original;
} Refusal;

__attribute__((used, section("__DATA,__interpose"))) static const Refusal refusals[] = {
    {(const void *)refuse_copy, (const void *)SecItemCopyMatching},
    {(const void *)refuse_add, (const void *)SecItemAdd},
    {(const void *)refuse_update, (const void *)SecItemUpdate},
    {(const void *)refuse_delete, (const void *)SecItemDelete},
    {(const void *)refuse_capture, (const void *)CGRequestScreenCaptureAccess},
    {(const void *)refuse_trust, (const void *)AXIsProcessTrustedWithOptions},
};
__attribute__((used, section("__DATA,__interpose"))) static const Refusal connection = {(const void *)refuse_connect,
                                                                                        (const void *)connect};

/// Whether the loader put the refusals in place: it answers with them when it is asked for those names.
static BOOL refuses(void) {
  const char *names[] = {"SecItemCopyMatching", "SecItemAdd",  "SecItemUpdate",
                         "SecItemDelete",       "CGRequestScreenCaptureAccess", "AXIsProcessTrustedWithOptions"};
  for (size_t at = 0; at < sizeof names / sizeof *names; at++) {
    if (dlsym(RTLD_DEFAULT, names[at]) != refusals[at].replacement) return NO;
  }
  return YES;
}

// ── what the system has of this program ─────────────────────────────────────────────────────

/// What the system says on a queue of its own.
static id heard(void (^ask)(void (^say)(id))) {
  __block id said;
  dispatch_semaphore_t done = dispatch_semaphore_create(0);
  ask(^(id what) {
    said = what;
    dispatch_semaphore_signal(done);
  });
  if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 20 * NSEC_PER_SEC)) != 0)
    [NSException raise:@"Silent" format:@"the system did not answer"];
  return said;
}

/// The notices of this program that lie in the notification center.
static NSArray<UNNotification *> *notices(void) {
  return heard(^(void (^say)(id)) {
    [UNUserNotificationCenter.currentNotificationCenter
        getDeliveredNotificationsWithCompletionHandler:^(NSArray<UNNotification *> *there) { say(there); }];
  });
}

/// A click on a notice as the system hands it to the program. The system makes one only for a hand.
@interface Clicked : NSObject
@property(strong) UNNotification *notification;
@property(copy) NSString *actionIdentifier;
@end
@implementation Clicked
@end

static id click_notice(NSString *name) {
  for (UNNotification *notice in notices()) {
    if (![notice.request.identifier isEqual:name]) continue;
    Clicked *click = [Clicked new];
    click.notification = notice;
    click.actionIdentifier = UNNotificationDefaultActionIdentifier;
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    [center.delegate userNotificationCenter:center
             didReceiveNotificationResponse:(UNNotificationResponse *)click
                      withCompletionHandler:^{}];
    return @YES;
  }
  return @NO;
}

static UInt32 number_of(AudioObjectID object, AudioObjectPropertySelector what) {
  AudioObjectPropertyAddress at = {what, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
  UInt32 number = 0, size = sizeof number;
  // A program that has just ended has none.
  return AudioObjectGetPropertyData(object, &at, 0, NULL, &size, &number) == noErr ? number : 0;
}

/// The processes that play on an output of this computer now, whoever they belong to.
static NSArray<NSNumber *> *players(void) {
  AudioObjectPropertyAddress all = {kAudioHardwarePropertyProcessObjectList, kAudioObjectPropertyScopeGlobal,
                                    kAudioObjectPropertyElementMain};
  AudioObjectID known[1024];
  UInt32 size = sizeof known;
  if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &all, 0, NULL, &size, known) != noErr)
    [NSException raise:@"Silent" format:@"the system does not say who plays"];
  NSMutableArray *playing = [NSMutableArray array];
  for (UInt32 at = 0; at < size / sizeof *known; at++) {
    if (number_of(known[at], kAudioProcessPropertyIsRunningOutput))
      [playing addObject:@(number_of(known[at], kAudioProcessPropertyPID))];
  }
  return playing;
}

/// What the system is asked beside the main thread, which may have to go on meanwhile. Nil: nothing of that kind.
static id ask_system(NSString *what) {
  if ([what isEqual:@"allow"]) {
    // Notices that go to the notification center and nowhere else: for those nobody is asked.
    UNAuthorizationOptions quietly = UNAuthorizationOptionProvisional | UNAuthorizationOptionAlert;
    return heard(^(void (^say)(id)) {
      [UNUserNotificationCenter.currentNotificationCenter
          requestAuthorizationWithOptions:quietly
                        completionHandler:^(BOOL may, NSError *_) { say(@(may)); }];
    });
  }
  if ([what isEqual:@"notices"]) {
    NSMutableArray *said = [NSMutableArray array];
    for (UNNotification *notice in notices()) {
      UNNotificationContent *content = notice.request.content;
      [said addObject:@{@"id" : notice.request.identifier, @"title" : content.title, @"body" : content.body}];
    }
    return said;
  }
  if ([what isEqual:@"forget"]) {
    [UNUserNotificationCenter.currentNotificationCenter removeAllDeliveredNotifications];
    return @YES;
  }
  if ([what isEqual:@"players"]) return players();
  return nil;
}

/// The entry `title` of `menu` or of one below it.
static NSMenuItem *entry(NSMenu *menu, NSString *title) {
  [menu update];
  for (NSMenuItem *item in menu.itemArray) {
    if ([item.title isEqual:title]) return item;
    NSMenuItem *below = item.submenu ? entry(item.submenu, title) : nil;
    if (below) return below;
  }
  return nil;
}

// ── the windows ─────────────────────────────────────────────────────────────────────────────

static NSWindow *window_of(NSDictionary *ask) {
  NSWindow *window = [NSApp windowWithWindowNumber:[ask[@"window"] integerValue]];
  if (!window) [NSException raise:@"NoWindow" format:@"there is no window %@", ask[@"window"]];
  return window;
}

/// A point of the content, from its upper left corner, as the window counts.
static NSPoint place(NSWindow *window, NSDictionary *ask) {
  NSView *view = window.contentView;
  CGFloat y = [ask[@"y"] doubleValue];
  NSPoint point = NSMakePoint([ask[@"x"] doubleValue], view.isFlipped ? y : view.bounds.size.height - y);
  return [view convertPoint:point toView:nil];
}

static void post_mouse(NSWindow *window, NSEventType type, NSPoint at, NSInteger clicks) {
  BOOL down = type == NSEventTypeLeftMouseDown;
  NSEvent *event = [NSEvent mouseEventWithType:type
                                      location:at
                                 modifierFlags:0
                                     timestamp:NSProcessInfo.processInfo.systemUptime
                                  windowNumber:window.windowNumber
                                       context:nil
                                   eventNumber:0
                                    clickCount:clicks
                                      pressure:down ? 1 : 0];
  [NSApp postEvent:event atStart:NO];
}

// ── what a window presented ─────────────────────────────────────────────────────────────────

static id<CAMetalDrawable> (*next_drawable)(CAMetalLayer *, SEL);
static char presented;

/// Hands a layer its next drawable as one that can be read, and remembers it. The one it handed out last is
/// what the window shows once the program is at rest.
static id<CAMetalDrawable> remembered(CAMetalLayer *layer, SEL name) {
  layer.framebufferOnly = NO;
  id<CAMetalDrawable> drawable = next_drawable(layer, name);
  if (drawable) objc_setAssociatedObject(layer, &presented, drawable.texture, OBJC_ASSOCIATION_RETAIN);
  return drawable;
}

static NSUInteger (*real_occlusion)(NSWindow *, SEL);

/// Has a window draw though nobody can see it: behind others, or while the screen is off. Its pixels are the
/// same, and nobody is disturbed; that it can be seen on a screen is not shown that way.
static NSUInteger never_covered(NSWindow *window, SEL name) {
  return real_occlusion(window, name) | NSWindowOcclusionStateVisible;
}

static void (*real_order)(NSWindow *, SEL, NSWindowOrderingMode, NSInteger);
static void (*real_level)(NSWindow *, SEL, NSInteger);

/// Whatever asks for it and wherever it is to go, a window that nobody is to see opens below everything there is, the
/// picture of the desktop as well. It is never above that, not for a moment, and does not take the keyboard.
static void behind(NSWindow *window) {
  // The level right below that of the desktop is the one its picture has.
  real_level(window, @selector(setLevel:), CGWindowLevelForKey(kCGMinimumWindowLevelKey) + 1);
  real_order(window, @selector(orderWindow:relativeTo:), NSWindowBelow, 0);
}
static void ordered(NSWindow *window, SEL name, NSWindowOrderingMode place, NSInteger other) {
  if (place == NSWindowOut) return real_order(window, name, place, other);
  behind(window);
}
static void ordered_by(NSWindow *window, SEL name, id sender) { behind(window); }
static void ordered_regardless(NSWindow *window, SEL name) { behind(window); }
static void leveled(NSWindow *window, SEL name, NSInteger level) {}

static void *instead(SEL name, void *does) {
  return (void *)method_setImplementation(class_getInstanceMethod(NSWindow.class, name), (IMP)does);
}

static void stay_unseen(void) {
  real_occlusion = instead(@selector(occlusionState), never_covered);
  real_level = instead(@selector(setLevel:), leveled);
  real_order = instead(@selector(orderWindow:relativeTo:), ordered);
  for (NSString *name in @[ @"orderFront:", @"orderBack:", @"makeKeyAndOrderFront:" ])
    instead(NSSelectorFromString(name), ordered_by);
  instead(@selector(orderFrontRegardless), ordered_regardless);
  setenv("CODEPUPPY_WINDOW_IS_BEHIND", @(getpid()).stringValue.UTF8String, 1);
}

static NSUInteger occlusion(NSWindow *window) {
  SEL name = @selector(occlusionState);
  return real_occlusion ? real_occlusion(window, name) : window.occlusionState;
}

static CALayer *metal_layer(CALayer *layer) {
  if (objc_getAssociatedObject(layer, &presented)) return layer;
  for (CALayer *below in layer.sublayers) {
    CALayer *found = metal_layer(below);
    if (found) return found;
  }
  return nil;
}

/// Writes what `window` shows into two files: its pixels, as bytes of red, green, blue and alpha, and a
/// picture to look at.
static NSDictionary *picture(NSWindow *window, NSDictionary *ask) {
  id<MTLTexture> texture = objc_getAssociatedObject(metal_layer(window.contentView.layer), &presented);
  if (!texture) [NSException raise:@"NoPicture" format:@"the window presented nothing"];
  BOOL blue_first = texture.pixelFormat == MTLPixelFormatBGRA8Unorm || texture.pixelFormat == MTLPixelFormatBGRA8Unorm_sRGB;
  if (!blue_first && texture.pixelFormat != MTLPixelFormatRGBA8Unorm_sRGB && texture.pixelFormat != MTLPixelFormatRGBA8Unorm) {
    [NSException raise:@"NoPicture" format:@"nobody reads the pixel format %lu", (unsigned long)texture.pixelFormat];
  }
  NSUInteger row = texture.width * 4;
  id<MTLBuffer> buffer = [texture.device newBufferWithLength:row * texture.height options:MTLResourceStorageModeShared];
  id<MTLCommandBuffer> commands = [[texture.device newCommandQueue] commandBuffer];
  id<MTLBlitCommandEncoder> copy = [commands blitCommandEncoder];
  [copy copyFromTexture:texture
                   sourceSlice:0
                   sourceLevel:0
                  sourceOrigin:MTLOriginMake(0, 0, 0)
                    sourceSize:MTLSizeMake(texture.width, texture.height, 1)
                      toBuffer:buffer
             destinationOffset:0
        destinationBytesPerRow:row
      destinationBytesPerImage:row * texture.height];
  [copy endEncoding];
  [commands commit];
  [commands waitUntilCompleted];
  uint8_t *pixels = buffer.contents;
  for (NSUInteger at = 0; blue_first && at < buffer.length; at += 4) {
    uint8_t blue = pixels[at];
    pixels[at] = pixels[at + 2];
    pixels[at + 2] = blue;
  }
  NSBitmapImageRep *image = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:&pixels
                                                                    pixelsWide:texture.width
                                                                    pixelsHigh:texture.height
                                                                 bitsPerSample:8
                                                               samplesPerPixel:4
                                                                      hasAlpha:YES
                                                                      isPlanar:NO
                                                                colorSpaceName:NSDeviceRGBColorSpace
                                                                   bytesPerRow:row
                                                                  bitsPerPixel:32];
  [[NSData dataWithBytes:pixels length:buffer.length] writeToFile:ask[@"pixels"] atomically:NO];
  [[image representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:ask[@"png"] atomically:NO];
  return @{@"width" : @(texture.width), @"height" : @(texture.height), @"scale" : @(window.backingScaleFactor)};
}

static id<NSTextInputClient> writer(NSDictionary *ask) {
  NSResponder *first = window_of(ask).firstResponder;
  if (![first conformsToProtocol:@protocol(NSTextInputClient)]) {
    [NSException raise:@"NoText" format:@"%@ takes no text", first.className];
  }
  return (id<NSTextInputClient>)first;
}

static id perform(NSDictionary *ask) {
  NSString *what = ask[@"do"];
  if ([what isEqual:@"facts"]) {
    NSArray *calls;
    @synchronized(asked) {
      calls = [asked copy];
    }
    return @{
      @"process" : @(getpid()),
      @"offline" : @(offline && dlsym(RTLD_DEFAULT, "connect") == (void *)refuse_connect),
      @"home" : NSHomeDirectory(),
      @"program" : NSProcessInfo.processInfo.arguments.firstObject,
      @"bundle" : NSBundle.mainBundle.bundlePath,
      @"identifier" : NSBundle.mainBundle.bundleIdentifier ?: @"",
      @"refuses" : @(refuses()),
      @"asked" : calls,
      @"activations" : @(activations),
    };
  }
  if ([what isEqual:@"windows"]) {
    NSMutableArray *windows = [NSMutableArray array];
    for (NSWindow *window in NSApp.windows) {
      if (![window.contentView conformsToProtocol:@protocol(NSTextInputClient)]) continue;
      NSSize size = window.contentView.bounds.size;
      [windows addObject:@{
        @"window" : @(window.windowNumber),
        @"title" : window.title,
        @"width" : @(size.width),
        @"height" : @(size.height),
        @"scale" : @(window.backingScaleFactor),
        @"visible" : @(window.isVisible),
        @"onScreen" : (occlusion(window) & NSWindowOcclusionStateVisible) ? @YES : @NO,
        @"key" : @(window.isKeyWindow),
      }];
    }
    return windows;
  }
  if ([what isEqual:@"picture"]) return picture(window_of(ask), ask);
  if ([what isEqual:@"click"]) {
    NSWindow *window = window_of(ask);
    NSPoint at = place(window, ask);
    post_mouse(window, NSEventTypeMouseMoved, at, 0);
    post_mouse(window, NSEventTypeLeftMouseDown, at, 1);
    post_mouse(window, NSEventTypeLeftMouseUp, at, 1);
    return @YES;
  }
  if ([what isEqual:@"move"]) {
    NSWindow *window = window_of(ask);
    post_mouse(window, NSEventTypeMouseMoved, place(window, ask), 0);
    return @YES;
  }
  if ([what isEqual:@"wheel"]) {
    NSWindow *window = window_of(ask);
    CGEventRef wheel =
        CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 1, (int32_t)[ask[@"by"] integerValue]);
    NSEvent *event = [NSEvent eventWithCGEvent:wheel];
    CFRelease(wheel);
    // It names no window, so it goes to the view under the pointer as the window would hand it on.
    [window.contentView scrollWheel:event];
    return @YES;
  }
  if ([what isEqual:@"click notice"]) return click_notice(ask[@"id"]);
  if ([what isEqual:@"menu"]) {
    // Chooses the entry of the menu bar with that title. No, if there is none that can be chosen.
    NSMenuItem *item = entry(NSApp.mainMenu, ask[@"title"]);
    if (!item.enabled) return @NO;
    [item.menu performActionForItemAtIndex:[item.menu indexOfItem:item]];
    return @YES;
  }
  if ([what isEqual:@"resize"]) {
    [window_of(ask) setContentSize:NSMakeSize([ask[@"width"] doubleValue], [ask[@"height"] doubleValue])];
    return @YES;
  }
  if ([what isEqual:@"raise"]) {
    // A window that is covered is not drawn. This one is over the others, and the keyboard stays with them.
    NSWindow *window = window_of(ask);
    window.level = NSFloatingWindowLevel;
    [window orderFrontRegardless];
    return @YES;
  }
  if ([what isEqual:@"focus"]) {
    // The window behaves as one with the keyboard, which stays where it is on this computer.
    NSNotificationName said = [ask[@"has"] boolValue] ? NSWindowDidBecomeKeyNotification : NSWindowDidResignKeyNotification;
    [NSNotificationCenter.defaultCenter postNotificationName:said object:window_of(ask)];
    return @YES;
  }
  if ([what isEqual:@"close"]) {
    // As the red button does.
    [window_of(ask) performClose:nil];
    return @YES;
  }
  if ([what isEqual:@"key"]) {
    NSWindow *window = window_of(ask);
    for (NSNumber *type in @[ @(NSEventTypeKeyDown), @(NSEventTypeKeyUp) ]) {
      NSEvent *event = [NSEvent keyEventWithType:type.unsignedIntegerValue
                                        location:NSZeroPoint
                                   modifierFlags:[ask[@"flags"] unsignedIntegerValue]
                                       timestamp:NSProcessInfo.processInfo.systemUptime
                                    windowNumber:window.windowNumber
                                         context:nil
                                      characters:ask[@"characters"]
                     charactersIgnoringModifiers:ask[@"characters"]
                                       isARepeat:NO
                                         keyCode:[ask[@"code"] unsignedShortValue]];
      [NSApp postEvent:event atStart:NO];
    }
    return @YES;
  }
  if ([what isEqual:@"mark"]) {
    NSString *text = ask[@"text"];
    [writer(ask) setMarkedText:text
                 selectedRange:NSMakeRange(text.length, 0)
              replacementRange:NSMakeRange(NSNotFound, 0)];
    return @([writer(ask) hasMarkedText]);
  }
  if ([what isEqual:@"write"]) {
    [writer(ask) insertText:ask[@"text"] replacementRange:NSMakeRange(NSNotFound, 0)];
    return @([writer(ask) hasMarkedText]);
  }
  if ([what isEqual:@"caret"]) {
    // Where the input method puts its list of candidates, counted from the upper left corner of the content.
    NSWindow *window = window_of(ask);
    NSRect rect = [writer(ask) firstRectForCharacterRange:NSMakeRange(0, 0) actualRange:NULL];
    NSRect inside = [window.contentView convertRect:[window convertRectFromScreen:rect] fromView:nil];
    CGFloat height = window.contentView.bounds.size.height;
    CGFloat y = window.contentView.isFlipped ? inside.origin.y : height - NSMaxY(inside);
    return @[ @(inside.origin.x), @(y), @(inside.size.width), @(inside.size.height) ];
  }
  [NSException raise:@"Unknown" format:@"nobody knows how to %@", what];
  return nil;
}

// ── the socket ──────────────────────────────────────────────────────────────────────────────

static NSDictionary *tried(id (^ask)(void)) {
  @try {
    return @{@"said" : ask()};
  } @catch (NSException *problem) {
    return @{@"error" : [NSString stringWithFormat:@"%@: %@", problem.name, problem.reason]};
  }
}

static NSDictionary *answer(NSData *line) {
  NSDictionary *ask = [NSJSONSerialization JSONObjectWithData:line options:0 error:nil];
  // Asked before there is a window, when the main thread serves nobody yet.
  if ([ask[@"do"] isEqual:@"facts"]) return @{@"said" : perform(ask)};
  __block id own;
  NSDictionary *of_system = tried(^{ return (own = ask_system(ask[@"do"])) ?: @NO; });
  if (own || of_system[@"error"]) return of_system;
  __block NSDictionary *said = @{@"error" : @"the main thread did not answer"};
  dispatch_semaphore_t done = dispatch_semaphore_create(0);
  dispatch_async(dispatch_get_main_queue(), ^{
    said = tried(^{ return perform(ask); });
    dispatch_semaphore_signal(done);
  });
  dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 20 * NSEC_PER_SEC));
  return said;
}

static void serve(int client) {
  NSMutableData *line = [NSMutableData data];
  char byte;
  while (read(client, &byte, 1) == 1) {
    if (byte != '\n') {
      [line appendBytes:&byte length:1];
      continue;
    }
    @autoreleasepool {
      NSMutableData *said = [[NSJSONSerialization dataWithJSONObject:answer(line) options:0 error:nil] mutableCopy];
      [said appendBytes:"\n" length:1];
      if (write(client, said.bytes, said.length) != (ssize_t)said.length) break;
    }
    line.length = 0;
  }
  close(client);
}

__attribute__((constructor)) static void start(void) {
  asked = [NSMutableArray array];
  offline = getenv("CODEPUPPY_WINDOW_OFFLINE") != NULL;
  // Only this program is driven, none that it starts.
  unsetenv("DYLD_INSERT_LIBRARIES");
  if (getenv("CODEPUPPY_WINDOW_UNSEEN")) stay_unseen();
  const char *path = getenv("CODEPUPPY_WINDOW_DRIVER");
  struct sockaddr_un address = {.sun_family = AF_UNIX};
  if (!path || strlen(path) >= sizeof address.sun_path) return;
  strcpy(address.sun_path, path);
  Method next = class_getInstanceMethod(CAMetalLayer.class, @selector(nextDrawable));
  next_drawable = (void *)method_setImplementation(next, (IMP)remembered);
  int server = socket(AF_UNIX, SOCK_STREAM, 0);
  if (bind(server, (struct sockaddr *)&address, sizeof address) != 0 || listen(server, 1) != 0) return;
  [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidBecomeActiveNotification
                                                  object:nil
                                                   queue:nil
                                              usingBlock:^(NSNotification *_) { activations++; }];
  [NSThread detachNewThreadWithBlock:^{
    for (int client; (client = accept(server, NULL, NULL)) >= 0;) serve(client);
  }];
}
