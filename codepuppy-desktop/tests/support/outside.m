// Somebody beside a program: what they can tell of it and do to it without being in it. A program of its own, which
// `outside.rs` compiles for a run and speaks to over its input and output, one JSON object per line.
//
// * It reads a program through the accessibility interface of the system, as a screen reader does, and presses
//   through that. It posts keys and clicks to that one process and to no other.
// * It keeps the clipboard of whoever works here in its memory while a test uses that, and puts it back when it is
//   told to, when the test ends and when it is stopped itself. What is on it is never said, printed or written.
// * It drags a file the way a hand does: from a window of its own to one of the program under test. For that and for
//   `touch` it moves the pointer of the computer, over windows of the test alone, and puts it back.
// * `outside watch` says when somebody touches the computer, or its screen goes dark or is locked.
//
// It never asks the system for a permission. What needs one it lacks is said by `may`, and is not tried.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <IOKit/IOKitLib.h>
#import <stdatomic.h>
#import <sys/stat.h>
#import <sys/time.h>

// ── the moment ──────────────────────────────────────────────────────────────────────────────

static id registry(const char *service, CFStringRef name) {
  io_registry_entry_t entry = strcmp(service, "Root") == 0
                                  ? IORegistryGetRootEntry(kIOMainPortDefault)
                                  : IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(service));
  if (!entry) return nil;
  id value = CFBridgingRelease(IORegistryEntryCreateCFProperty(entry, name, kCFAllocatorDefault, 0));
  IOObjectRelease(entry);
  return value;
}

/// For how many seconds no hand has touched the computer. What cannot be told is no time at all.
static double idle(void) {
  NSNumber *nanoseconds = registry("IOHIDSystem", CFSTR("HIDIdleTime"));
  return nanoseconds ? nanoseconds.doubleValue / NSEC_PER_SEC : 0;
}

/// A screen nobody can tell is taken for a locked one.
static BOOL locked(void) {
  NSNumber *is = registry("Root", CFSTR("IOConsoleLocked"));
  return !is || is.boolValue;
}

static BOOL dark(void) { return CGDisplayIsAsleep(CGMainDisplayID()); }

/// Whether somebody may be working here, who is not to notice this program: `CODEPUPPY_WINDOW_UNSEEN`. The pointer and
/// the clipboard are theirs then.
static BOOL is_unseen(void) { return getenv("CODEPUPPY_WINDOW_UNSEEN") != NULL; }

/// The file whose age says when the computer was last touched from here: by the pointer of a test or by one of its keys.
static NSString *own_hand;
/// To be called right before whatever may count as a touch, and once more after the last.
static void touches_it(void) {
  if (!own_hand) return;
  close(open(own_hand.fileSystemRepresentation, O_WRONLY | O_CREAT, 0600));
  utimes(own_hand.fileSystemRepresentation, NULL);
}
/// For how many seconds it was not touched from here.
static double since_own(NSString *file) {
  struct stat seen;
  if (!file.length || stat(file.fileSystemRepresentation, &seen) != 0) return INFINITY;
  return NSDate.date.timeIntervalSince1970 - seen.st_mtimespec.tv_sec - seen.st_mtimespec.tv_nsec / 1e9;
}

/// Says what there is to say once: that somebody touched the computer, or that its screen is no longer one a window
/// can be seen on. What the test does with the pointer and the keys is told by the file `own` (`touches_it`).
static int watch(NSString *own) {
  double last = NSProcessInfo.processInfo.systemUptime - idle();
  printf("watching\n");
  fflush(stdout);
  for (;; usleep(100 * 1000)) {
    const char *gone = locked() ? "locked" : dark() ? "dark" : NULL;
    double untouched = idle(), touched = NSProcessInfo.processInfo.systemUptime - untouched;
    if (!gone && touched > last + 0.5) {
      if (untouched + 0.3 < since_own(own)) gone = "touched";
      last = touched;
    }
    // Whoever listened is gone.
    if (getppid() == 1) return 0;
    if (!gone) continue;
    printf("%s\n", gone);
    fflush(stdout);
    return 0;
  }
}

// ── the clipboard ───────────────────────────────────────────────────────────────────────────

/// One dictionary for each thing on it: what it is as every type it has.
static NSArray<NSDictionary<NSPasteboardType, NSData *> *> *kept;
static NSPasteboard *board;
/// The state of the clipboard as this program left it. Another one is somebody else's, and stays.
static NSInteger ours;

/// What is on the clipboard, whole, or nil when some of it cannot be read.
static NSArray *read_board(void) {
  NSMutableArray *things = [NSMutableArray array];
  for (NSPasteboardItem *item in board.pasteboardItems) {
    NSMutableDictionary *thing = [NSMutableDictionary dictionary];
    for (NSPasteboardType type in item.types) {
      NSData *data = [item dataForType:type];
      if (!data) return nil;
      thing[type] = data;
    }
    [things addObject:thing];
  }
  return things;
}

static void write_board(NSArray<NSDictionary<NSPasteboardType, NSData *> *> *things, BOOL is_test) {
  // What a test puts there is for this computer alone, and nothing that keeps a history is to have it.
  if (is_test)
    [board prepareForNewContentsWithOptions:NSPasteboardContentsCurrentHostOnly];
  else
    [board clearContents];
  NSMutableArray *items = [NSMutableArray array];
  for (NSDictionary<NSPasteboardType, NSData *> *thing in things) {
    NSPasteboardItem *item = [NSPasteboardItem new];
    for (NSPasteboardType type in thing) [item setData:thing[type] forType:type];
    if (is_test) [item setData:NSData.data forType:@"org.nspasteboard.TransientType"];
    [items addObject:item];
  }
  if (items.count && ![board writeObjects:items]) [NSException raise:@"Clipboard" format:@"nothing is taken"];
  ours = board.changeCount;
}

/// Puts back what was there. Says `other` when somebody has put something else there meanwhile: that is left alone.
static NSString *give_back(void) {
  @synchronized(NSPasteboard.class) {
    if (!kept) return @"nothing";
    NSArray *was = kept;
    if (board.changeCount != ours) {
      kept = nil;
      return @"other";
    }
    write_board(was, NO);
    BOOL whole = [read_board() isEqual:was];
    kept = nil;
    return whole ? @"whole" : @"changed";
  }
}

static NSData *data_of(NSDictionary *what) {
  if (what[@"text"]) return [what[@"text"] dataUsingEncoding:NSUTF8StringEncoding];
  return [NSData dataWithContentsOfFile:what[@"file"]];
}

static id clipboard(NSDictionary *ask) {
  NSString *what = ask[@"does"];
  if ([what isEqual:@"keep"]) {
    if (is_unseen() && !ask[@"board"]) return @"the clipboard belongs to whoever works here";
    // A name is that of a clipboard of the test's own.
    board = ask[@"board"] ? [NSPasteboard pasteboardWithName:ask[@"board"]] : NSPasteboard.generalPasteboard;
    if (@available(macOS 15.4, *)) {
      NSPasteboardAccessBehavior may = board.accessBehavior;
      if (!ask[@"board"] && (may == NSPasteboardAccessBehaviorAsk || may == NSPasteboardAccessBehaviorAlwaysDeny))
        return @"the system would ask whether this may read the clipboard";
    }
    ours = board.changeCount;
    kept = read_board();
    // Something changed it while it was read, or does not say what it promised.
    if (!kept || board.changeCount != ours) {
      kept = nil;
      return @"what is on the clipboard cannot be kept whole";
    }
    return @"kept";
  }
  if ([what isEqual:@"put"]) {
    if (!kept) [NSException raise:@"Clipboard" format:@"nothing is kept, so nothing is put there"];
    if (board.changeCount != ours) [NSException raise:@"Clipboard" format:@"somebody else uses it"];
    write_board(@[ @{ask[@"type"] : data_of(ask)} ], YES);
    return @YES;
  }
  if ([what isEqual:@"give back"]) return give_back();
  [NSException raise:@"Unknown" format:@"nobody knows how to %@", what];
  return nil;
}

// ── another program, through the accessibility interface ────────────────────────────────────

/// What the last look at a program found, in the order it was said.
static NSMutableArray *found;

static NSArray<NSString *> *fields(void) {
  return @[
    @"AXRole", @"AXSubrole", @"AXTitle", @"AXDescription", @"AXValue", @"AXIdentifier", @"AXHelp", @"AXPlaceholderValue",
    @"AXEnabled", @"AXFocused", @"AXPosition", @"AXSize", @"AXChildren", @"AXSelected", @"AXExpanded"
  ];
}

static NSDictionary *said_of(NSArray *values, NSInteger above) {
  NSMutableDictionary *said = [NSMutableDictionary dictionaryWithObject:@(above) forKey:@"in"];
  CGPoint at = CGPointZero;
  CGSize size = CGSizeZero;
  for (NSUInteger field = 0; field < values.count; field++) {
    NSString *name = [fields()[field] substringFromIndex:2].lowercaseString;
    id value = values[field];
    if ([value isKindOfClass:NSString.class] || [value isKindOfClass:NSNumber.class]) said[name] = value;
    if (CFGetTypeID((__bridge CFTypeRef)value) != AXValueGetTypeID()) continue;
    if ([name isEqual:@"position"]) AXValueGetValue((__bridge AXValueRef)value, kAXValueTypeCGPoint, &at);
    if ([name isEqual:@"size"]) AXValueGetValue((__bridge AXValueRef)value, kAXValueTypeCGSize, &size);
  }
  said[@"rect"] = @[ @(at.x), @(at.y), @(size.width), @(size.height) ];
  return said;
}

/// Everything the program `process` tells a screen reader, each with the place of what it is in.
static NSArray *tree(pid_t process) {
  AXUIElementRef program = AXUIElementCreateApplication(process);
  AXUIElementSetMessagingTimeout(program, 5);
  found = [NSMutableArray array];
  NSMutableArray *said = [NSMutableArray array], *left = [NSMutableArray arrayWithObject:@[ CFBridgingRelease(program), @(-1) ]];
  while (left.count && found.count < 5000) {
    NSArray *next = left.firstObject;
    [left removeObjectAtIndex:0];
    CFArrayRef values = NULL;
    AXUIElementRef element = (__bridge AXUIElementRef)next[0];
    if (AXUIElementCopyMultipleAttributeValues(element, (__bridge CFArrayRef)fields(), 0, &values) != kAXErrorSuccess) continue;
    NSArray *all = CFBridgingRelease(values);
    // Behind a locked screen the system says of a program that it is in itself, without an end.
    if ([next[1] integerValue] >= 0 && [all[0] isEqual:@"AXApplication"]) continue;
    NSInteger here = found.count;
    [found addObject:next[0]];
    [said addObject:said_of(all, [next[1] integerValue])];
    // The menu bar is there for every program and has nothing of this one's page.
    if ([all[0] isEqual:@"AXMenuBar"]) continue;
    NSArray *below = all[12];
    if (![below isKindOfClass:NSArray.class]) continue;
    for (id child in below) [left addObject:@[ child, @(here) ]];
  }
  return said;
}

static AXUIElementRef element_of(NSDictionary *ask) {
  NSUInteger at = [ask[@"at"] unsignedIntegerValue];
  if (at >= found.count) [NSException raise:@"NoElement" format:@"nothing was found at %@", ask[@"at"]];
  return (__bridge AXUIElementRef)found[at];
}

/// The name of an error, for whoever reads why something was not done.
static id done(AXError error) { return error == kAXErrorSuccess ? (id)@YES : [NSString stringWithFormat:@"error %d", error]; }

static id focused(pid_t process) {
  AXUIElementRef program = AXUIElementCreateApplication(process);
  AXUIElementSetMessagingTimeout(program, 5);
  CFTypeRef element = NULL;
  AXError error = AXUIElementCopyAttributeValue(program, kAXFocusedUIElementAttribute, &element);
  CFRelease(program);
  if (error != kAXErrorSuccess) return NSNull.null;
  id owned = CFBridgingRelease(element);
  CFArrayRef values = NULL;
  AXUIElementCopyMultipleAttributeValues((__bridge AXUIElementRef)owned, (__bridge CFArrayRef)fields(), 0, &values);
  return values ? said_of(CFBridgingRelease(values), -1) : (id)NSNull.null;
}

// ── windows, keys and the pointer ───────────────────────────────────────────────────────────

/// The windows the system has of `process`, or of everybody where that is 0, the uppermost first.
static NSArray *windows(pid_t process, CGWindowListOption which) {
  NSMutableArray *said = [NSMutableArray array];
  for (NSDictionary *window in CFBridgingRelease(CGWindowListCopyWindowInfo(which, kCGNullWindowID))) {
    if (process && [window[(id)kCGWindowOwnerPID] intValue] != process) continue;
    CGRect rect = CGRectZero;
    CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)window[(id)kCGWindowBounds], &rect);
    [said addObject:@{
      @"window" : window[(id)kCGWindowNumber],
      @"process" : window[(id)kCGWindowOwnerPID],
      @"level" : window[(id)kCGWindowLayer],
      @"shown" : window[(id)kCGWindowIsOnscreen] ?: @NO,
      @"rect" : @[ @(rect.origin.x), @(rect.origin.y), @(rect.size.width), @(rect.size.height) ],
    }];
  }
  return said;
}

/// Where an event names its window; the system fills it in for one that comes from a hand.
enum { WINDOW_OF_EVENT = 51 };

/// The keys of the figures as macOS numbers them, from 0 to 9.
static const CGKeyCode key_of_figure[] = {29, 18, 19, 20, 21, 23, 22, 26, 28, 25};

static void post_key(NSDictionary *ask, CGKeyCode code, NSString *writes, CGEventFlags flags) {
  UniChar units[20];
  NSUInteger length = MIN(writes.length, 20);
  [writes getCharacters:units range:NSMakeRange(0, length)];
  for (int down = 1; down >= 0; down--) {
    CGEventRef event = CGEventCreateKeyboardEvent(NULL, code, down);
    CGEventSetFlags(event, flags);
    // The system takes the letter of a shortcut from its key. With one written into it no menu knows it, of any program.
    if (length && !(flags & kCGEventFlagMaskCommand)) CGEventKeyboardSetUnicodeString(event, length, units);
    if (ask[@"window"]) CGEventSetIntegerValueField(event, WINDOW_OF_EVENT, [ask[@"window"] integerValue]);
    // Also what goes to one program alone counts as a touch of the computer.
    touches_it();
    CGEventPostToPid([ask[@"process"] intValue], event);
    CFRelease(event);
  }
}

/// Clicks at a point of the screen, for `process` alone: the pointer stays where it is.
static void post_click(NSDictionary *ask) {
  CGPoint at = CGPointMake([ask[@"x"] doubleValue], [ask[@"y"] doubleValue]);
  for (NSNumber *type in @[ @(kCGEventMouseMoved), @(kCGEventLeftMouseDown), @(kCGEventLeftMouseUp) ]) {
    CGEventRef event = CGEventCreateMouseEvent(NULL, type.unsignedIntValue, at, kCGMouseButtonLeft);
    CGEventSetIntegerValueField(event, kCGMouseEventClickState, 1);
    for (NSNumber *field in @[ @(WINDOW_OF_EVENT), @(kCGMouseEventWindowUnderMousePointer), @(kCGMouseEventWindowUnderMousePointerThatCanHandleThisEvent) ])
      CGEventSetIntegerValueField(event, field.unsignedIntValue, [ask[@"window"] integerValue]);
    touches_it();
    CGEventPostToPid([ask[@"process"] intValue], event);
    CFRelease(event);
    usleep(20 * 1000);
  }
}

static CGPoint pointer(void) {
  CGEventRef now = CGEventCreate(NULL);
  CGPoint at = CGEventGetLocation(now);
  CFRelease(now);
  return at;
}

static id on_main(id (^work)(void)) {
  __block id said;
  dispatch_sync(dispatch_get_main_queue(), ^{ said = work(); });
  return said;
}

/// The program whose window the system hands a click at `at`. The system itself is asked: over the whole screen, and above
/// every ordinary window, lie some of the Dock and of the notification center that let a click through.
static pid_t whose(CGPoint at) {
  CGFloat height = CGDisplayBounds(CGMainDisplayID()).size.height;
  NSNumber *number = on_main(^id {
    return @([NSWindow windowNumberAtPoint:NSMakePoint(at.x, height - at.y) belowWindowWithWindowNumber:0]);
  });
  for (NSDictionary *one in windows(0, kCGWindowListOptionOnScreenOnly))
    if ([one[@"window"] isEqual:number]) return [one[@"process"] intValue];
  return 0;
}

/// Moves the pointer of the computer or presses its button, and says whether it is there then: when it is not, a hand
/// moved it.
static BOOL point(CGEventType type, CGPoint at) {
  CGEventRef event = CGEventCreateMouseEvent(NULL, type, at, kCGMouseButtonLeft);
  CGEventSetIntegerValueField(event, kCGMouseEventClickState, 1);
  touches_it();
  CGEventPost(kCGHIDEventTap, event);
  CFRelease(event);
  usleep(30 * 1000);
  CGPoint is = pointer();
  return hypot(is.x - at.x, is.y - at.y) < 3;
}

/// Does `work` with the pointer, which is back in its place afterwards.
static id with_pointer(id (^work)(void)) {
  if (is_unseen()) return @"the pointer belongs to whoever works here";
  if (locked() || dark()) return @"the screen is locked or dark";
  CGPoint was = pointer();
  @try {
    return work();
  } @finally {
    touches_it();
    CGWarpMouseCursorPosition(was);
    CGAssociateMouseAndMouseCursorPosition(true);
    touches_it();
  }
}

/// A click of the hand on a window of `process`, and on no other: the system brings that forward and gives it the
/// keyboard, as for anybody who clicks there.
static id touch(NSDictionary *ask) {
  CGPoint at = CGPointMake([ask[@"x"] doubleValue], [ask[@"y"] doubleValue]);
  return with_pointer(^id {
    if (whose(at) != [ask[@"process"] intValue]) return @"another window is there";
    if (!point(kCGEventMouseMoved, at)) return @"a hand moved the pointer";
    if (whose(at) != [ask[@"process"] intValue]) return @"another window is there";
    point(kCGEventLeftMouseDown, at);
    point(kCGEventLeftMouseUp, at);
    return @YES;
  });
}

// ── a file that is dragged ──────────────────────────────────────────────────────────────────

/// The window a file is dragged from. It begins a session of the system, with what the system makes of the press.
@interface Source : NSView <NSDraggingSource>
@property(copy) NSString *file;
@end

/// What became of the drag: -1 while it goes on, and otherwise what the window it ended on does with the file.
static _Atomic long outcome;
static _Atomic BOOL is_dragging;

@implementation Source
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
  return YES;
}
- (void)drawRect:(NSRect)rect {
  [NSColor.systemGrayColor setFill];
  NSRectFill(rect);
}
- (void)mouseDown:(NSEvent *)event {
  NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:[NSURL fileURLWithPath:self.file]];
  NSRect frame = {[self convertPoint:event.locationInWindow fromView:nil], {32, 32}};
  [item setDraggingFrame:frame contents:[NSWorkspace.sharedWorkspace iconForFile:self.file]];
  is_dragging = [self beginDraggingSessionWithItems:@[ item ] event:event source:self] != nil;
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
  return NSDragOperationCopy;
}
- (void)draggingSession:(NSDraggingSession *)session endedAtPoint:(NSPoint)point operation:(NSDragOperation)operation {
  outcome = operation;
}
@end

/// Drags `file` from a window of this program at `from` onto the window of `process` at `to`, points of the screen.
static id drag(NSDictionary *ask) {
  if (is_unseen()) return @"the pointer belongs to whoever works here";
  CGPoint from = CGPointMake([ask[@"from"][0] doubleValue], [ask[@"from"][1] doubleValue]);
  CGPoint to = CGPointMake([ask[@"to"][0] doubleValue], [ask[@"to"][1] doubleValue]);
  pid_t process = [ask[@"process"] intValue];
  __block NSWindow *window;
  on_main(^id {
    // The system counts from the lower left corner of the first display.
    CGFloat height = CGDisplayBounds(CGMainDisplayID()).size.height;
    NSRect rect = NSMakeRect(from.x - 40, height - from.y - 40, 80, 80);
    window = [[NSPanel alloc] initWithContentRect:rect
                                        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                                          backing:NSBackingStoreBuffered
                                            defer:NO];
    Source *source = [[Source alloc] initWithFrame:NSMakeRect(0, 0, 80, 80)];
    source.file = ask[@"file"];
    window.contentView = source;
    window.level = NSStatusWindowLevel;
    window.releasedWhenClosed = NO;
    [window orderFrontRegardless];
    return nil;
  });
  usleep(300 * 1000);
  outcome = -1;
  is_dragging = NO;
  id said = with_pointer(^id {
    if (whose(from) != getpid()) return @"another window is over the one the file is in";
    if (whose(to) != process) return @"another window is over the one the file goes to";
    if (!point(kCGEventMouseMoved, from)) return @"a hand moved the pointer";
    point(kCGEventLeftMouseDown, from);
    BOOL stays = YES;
    for (int step = 1; stays && step <= 20; step++)
      stays = point(kCGEventLeftMouseDragged, CGPointMake(from.x + (to.x - from.x) * step / 20, from.y + (to.y - from.y) * step / 20));
    for (int wait = 0; stays && wait < 10; wait++) stays = point(kCGEventLeftMouseDragged, to);
    // The button is let go of over the file's own window when something is not as it was: nothing is dropped there.
    BOOL is_there = stays && whose(to) == process;
    if (!is_there) point(kCGEventLeftMouseDragged, from);
    point(kCGEventLeftMouseUp, is_there ? to : from);
    for (int wait = 0; outcome < 0 && wait < 100; wait++) usleep(20 * 1000);
    if (!is_there) return stays ? @"another window is over the one the file goes to" : @"a hand moved the pointer";
    if (!is_dragging) return @"the system began no dragging session";
    return outcome > 0 ? @YES : @"the window did not take the file";
  });
  on_main(^id {
    [window close];
    return nil;
  });
  return said;
}

// ── what it is asked ────────────────────────────────────────────────────────────────────────

static id perform(NSDictionary *ask) {
  NSString *what = ask[@"do"];
  pid_t process = [ask[@"process"] intValue];
  if ([what isEqual:@"may"]) {
    // None of these asks: they say what was granted before.
    return @{
      @"reads" : @((BOOL)AXIsProcessTrusted()),
      @"posts" : @((BOOL)CGPreflightPostEventAccess()),
      @"locked" : @(locked()),
      @"dark" : @(dark()),
      @"idle" : @(idle()),
      // Never is a long time ago.
      @"own" : @(MIN(since_own(own_hand), 1e9)),
      @"front" : @(NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier),
    };
  }
  if ([@[ @"press", @"reach" ] containsObject:what]) touches_it();
  if ([what isEqual:@"tree"]) return tree(process);
  if ([what isEqual:@"focused"]) return focused(process);
  if ([what isEqual:@"press"]) return done(AXUIElementPerformAction(element_of(ask), kAXPressAction));
  if ([what isEqual:@"reach"]) return done(AXUIElementSetAttributeValue(element_of(ask), kAXFocusedAttribute, kCFBooleanTrue));
  if ([what isEqual:@"windows"]) return windows(process, kCGWindowListOptionAll);
  if ([what isEqual:@"key"]) {
    post_key(ask, [ask[@"code"] unsignedShortValue], ask[@"characters"], [ask[@"flags"] unsignedLongLongValue]);
    return @YES;
  }
  if ([what isEqual:@"type"]) {
    // Letter by letter: a program may take less than an event can carry.
    NSString *text = ask[@"text"];
    [text enumerateSubstringsInRange:NSMakeRange(0, text.length)
                             options:NSStringEnumerationByComposedCharacterSequences
                          usingBlock:^(NSString *letter, NSRange _, NSRange __, BOOL *___) {
                            unichar first = [letter characterAtIndex:0];
                            BOOL is_figure = first >= '0' && first <= '9';
                            post_key(ask, is_figure ? key_of_figure[first - '0'] : 0, letter, 0);
                            usleep(8 * 1000);
                          }];
    return @YES;
  }
  if ([what isEqual:@"click"]) {
    post_click(ask);
    return @YES;
  }
  if ([what isEqual:@"touch"]) return touch(ask);
  if ([what isEqual:@"drag"]) return drag(ask);
  if ([what isEqual:@"clipboard"]) return clipboard(ask);
  [NSException raise:@"Unknown" format:@"nobody knows how to %@", what];
  return nil;
}

static void leave(void) {
  give_back();
  exit(0);
}

static void serve(void) {
  char *line = NULL;
  size_t room = 0;
  while (getline(&line, &room, stdin) > 0) {
    @autoreleasepool {
      NSDictionary *said;
      @try {
        NSData *bytes = [NSData dataWithBytes:line length:strlen(line)];
        said = @{@"said" : perform([NSJSONSerialization JSONObjectWithData:bytes options:0 error:nil])};
      } @catch (NSException *problem) {
        said = @{@"error" : [NSString stringWithFormat:@"%@: %@", problem.name, problem.reason]};
      }
      NSData *bytes = [NSJSONSerialization dataWithJSONObject:said options:0 error:nil];
      printf("%.*s\n", (int)bytes.length, (const char *)bytes.bytes);
      fflush(stdout);
    }
  }
  leave();
}

int main(int count, const char **words) {
  @autoreleasepool {
    if (count > 1 && strcmp(words[1], "watch") == 0) return watch(count > 2 ? @(words[2]) : @"");
    if (count > 1) own_hand = @(words[1]);
    // Whoever stops this program gets the clipboard back as well. That cannot be done in the handler of a signal.
    for (NSNumber *stop in @[ @SIGTERM, @SIGINT, @SIGHUP ]) {
      signal(stop.intValue, SIG_IGN);
      dispatch_source_t told = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, stop.intValue, 0, dispatch_get_global_queue(0, 0));
      dispatch_source_set_event_handler(told, ^{ leave(); });
      dispatch_resume(told);
      CFBridgingRetain(told);
    }
    signal(SIGPIPE, SIG_IGN);
    [NSApplication sharedApplication].activationPolicy = NSApplicationActivationPolicyAccessory;
    [NSThread detachNewThreadWithBlock:^{ serve(); }];
    [NSApp run];
  }
  return 0;
}
