// Stands between `@parcel/watcher` and the file events of macOS and brings about, whenever it is asked to, the two orders that otherwise
// take luck: it is loaded in front of the module (`DYLD_INSERT_LIBRARIES`) and holds a thread until the other one has gone on.
//
//   ORDER=open    the start of a stream does not return before a callback has told of the file `held`
//   ORDER=close   the system has an event and has looked up the stream it is for. It goes on once another thread has freed that stream, or
//                 has left that to this one. The file `HELD` says that it waits.
//
// A fault ends the process here with 70 and a word of where it was, so that the system keeps no report of a crash.
#include <CoreServices/CoreServices.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

typedef struct {
  FSEventStreamCallback callback;
  void *info;
} Module;

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
/// The callback of `held` has run, the system has looked up a stream, and the end of that one is under way.
static bool run, found, ending;
static const char *volatile place = "before any event";
/// The stream whose end is held up, and the thread that has just looked it up.
static const void *volatile watched;
static volatile pthread_t finder;

static void end(const char *how, int code) {
  const char *said[] = {"orders: ", how, "\n"};
  for (size_t at = 0; at < 3; at++) write(STDOUT_FILENO, said[at], strlen(said[at]));
  _exit(code);
}
static void fault(int number) { end(place, 70); }

static bool asked(const char *order) {
  const char *given = getenv("ORDER");
  return given && strcmp(given, order) == 0;
}
static void reached(bool *step) {
  pthread_mutex_lock(&lock);
  *step = true;
  pthread_cond_broadcast(&changed);
  pthread_mutex_unlock(&lock);
}
static bool has(const bool *step) {
  pthread_mutex_lock(&lock);
  bool so = *step;
  pthread_mutex_unlock(&lock);
  return so;
}
/// An order that does not come about proves nothing, whatever becomes of the process.
static void until(const bool *step) {
  struct timespec limit;
  clock_gettime(CLOCK_REALTIME, &limit);
  limit.tv_sec += 30;
  pthread_mutex_lock(&lock);
  while (!*step)
    if (pthread_cond_timedwait(&changed, &lock, &limit)) end("the order did not come about", 71);
  pthread_mutex_unlock(&lock);
}

static void tell(ConstFSEventStreamRef stream, void *info, size_t count, void *paths, const FSEventStreamEventFlags flags[], const FSEventStreamEventId ids[]) {
  const Module *module = info;
  bool held = false;
  for (size_t at = 0; at < count; at++) {
    const char *path = ((char **)paths)[at], *name = strrchr(path, '/');
    held |= name && strcmp(name, "/held") == 0;
  }
  place = "a fault in the callback of the module";
  module->callback(stream, module->info, count, paths, flags, ids);
  place = "a fault of the system after the callback";
  if (held) reached(&run);
}

static FSEventStreamRef create(CFAllocatorRef allocator, FSEventStreamCallback callback, FSEventStreamContext *context, CFArrayRef paths, FSEventStreamEventId since, CFTimeInterval latency, FSEventStreamCreateFlags flags) {
  // Later than the runtime, which has a handler of its own for these.
  signal(SIGSEGV, fault);
  signal(SIGBUS, fault);
  Module *module = malloc(sizeof *module);
  *module = (Module){callback, context->info};
  FSEventStreamContext own = *context;
  own.info = module;
  FSEventStreamRef stream = FSEventStreamCreate(allocator, tell, &own, paths, since, latency, flags);
  if (asked("close")) watched = stream;
  return stream;
}
static Boolean start(FSEventStreamRef stream) {
  Boolean started = FSEventStreamStart(stream);
  if (started && asked("open")) until(&run);
  return started;
}
static void release(FSEventStreamRef stream) {
  FSEventStreamRelease(stream);
  if (has(&found)) reached(&ending);
}
static void perform(CFRunLoopRef loop, CFTypeRef mode, void (^block)(void)) {
  CFRunLoopPerformBlock(loop, mode, block);
  if (has(&found)) reached(&ending);
}

/// The system keeps its streams in a table with a lock.
static const void *look_up(CFDictionaryRef table, const void *key) {
  const void *value = CFDictionaryGetValue(table, key);
  if (value && value == watched) finder = pthread_self();
  return value;
}
static int unlock(pthread_mutex_t *mutex) {
  int result = pthread_mutex_unlock(mutex);
  if (finder && finder == pthread_self()) {
    finder = NULL;
    watched = NULL;
    reached(&found);
    close(open(getenv("HELD"), O_CREAT | O_WRONLY, 0600));
    until(&ending);
    place = "a fault of the system with a stream that is gone";
  }
  return result;
}

__attribute__((used, section("__DATA,__interpose"))) static const struct {
  const void *with, *of;
} between[] = {
    {(const void *)create, (const void *)FSEventStreamCreate},
    {(const void *)start, (const void *)FSEventStreamStart},
    {(const void *)release, (const void *)FSEventStreamRelease},
    {(const void *)perform, (const void *)CFRunLoopPerformBlock},
    {(const void *)look_up, (const void *)CFDictionaryGetValue},
    {(const void *)unlock, (const void *)pthread_mutex_unlock},
};
