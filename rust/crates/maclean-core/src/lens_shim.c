// Small C shim in front of FSEvents so the Rust side never redeclares symbols
// that monitor_engine.rs already binds. Only what the lens cache needs.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <CoreServices/CoreServices.h>

typedef struct {
    char **paths;
    uint32_t *flags;
    size_t count;
    size_t capacity;
    int unusable;
    int history_done;
    uint64_t since;
} lens_replay;

void lens_replay_free(lens_replay *replay);

static int lens_replay_reserve(lens_replay *out) {
    if (out->count < out->capacity) return 1;
    size_t next = out->capacity ? out->capacity * 2 : 64;
    char **paths = realloc(out->paths, next * sizeof(char *));
    if (!paths) { out->unusable = 1; return 0; }
    out->paths = paths;
    uint32_t *flags = realloc(out->flags, next * sizeof(uint32_t));
    if (!flags) { out->unusable = 1; return 0; }
    out->flags = flags;
    out->capacity = next;
    return 1;
}

static void lens_replay_push(lens_replay *out, const char *path, uint32_t flag) {
    if (!path) return;
    // A journal this large means the snapshot is far behind; a full scan is
    // cheaper and safer than holding every path in memory.
    if (out->count >= 200000) { out->unusable = 1; return; }
    if (!lens_replay_reserve(out)) return;
    out->paths[out->count] = strdup(path);
    if (!out->paths[out->count]) { out->unusable = 1; return; }
    out->flags[out->count] = flag;
    out->count++;
}

static void lens_replay_callback(ConstFSEventStreamRef stream, void *info, size_t count,
                                 void *paths, const FSEventStreamEventFlags flags[],
                                 const FSEventStreamEventId ids[]) {
    (void)stream;
    lens_replay *out = (lens_replay *)info;
    // Without kFSEventStreamCreateFlagUseCFTypes the paths are a plain
    // array of C strings, not a CFArray.
    char **list = (char **)paths;
    for (size_t i = 0; i < count; i++) {
        FSEventStreamEventFlags flag = flags[i];
        if (flag & (kFSEventStreamEventFlagUserDropped |
                    kFSEventStreamEventFlagKernelDropped |
                    kFSEventStreamEventFlagEventIdsWrapped)) {
            out->unusable = 1;
        }
        if (flag & kFSEventStreamEventFlagHistoryDone) {
            out->history_done = 1;
            continue;
        }
        // Historical playback may include the chunk that holds the since id,
        // including events at or before it. The snapshot already covers those.
        if ((uint64_t)ids[i] <= out->since) continue;
        lens_replay_push(out, list[i], (uint32_t)flag);
    }
}

static int lens_uuid_for_device(dev_t dev, char *out, size_t size, uint64_t *device_out) {
    CFUUIDRef uuid = FSEventsCopyUUIDForDevice(dev);
    if (!uuid) return 0;
    CFStringRef text = CFUUIDCreateString(NULL, uuid);
    int ok = 0;
    if (text) {
        ok = CFStringGetCString(text, out, (CFIndex)size, kCFStringEncodingUTF8) ? 1 : 0;
        CFRelease(text);
    }
    CFRelease(uuid);
    if (ok) *device_out = (uint64_t)dev;
    return ok;
}

/// Copies the UUID of the FSEvents journal that covers `path`, writes the
/// device that owns that journal to `device_out`, and the most recently
/// generated event id to `event_id_out`. The id is read first, so a change
/// made while this runs is replayed by the next scan rather than lost. Returns
/// 1 on success. On APFS the journal lives on the data volume even when the
/// path's own st_dev has no FSEvents database, so that device is tried too.
int lens_journal_marker(const char *path, char *out, size_t size,
                        uint64_t *device_out, uint64_t *event_id_out) {
    uint64_t current = (uint64_t)FSEventsGetCurrentEventId();
    struct stat st;
    if (stat(path, &st) != 0) return 0;
    if (lens_uuid_for_device(st.st_dev, out, size, device_out)) {
        *event_id_out = current;
        return 1;
    }
    struct stat data;
    if (stat("/System/Volumes/Data", &data) == 0 && data.st_dev != st.st_dev &&
        lens_uuid_for_device(data.st_dev, out, size, device_out)) {
        *event_id_out = current;
        return 1;
    }
    struct stat boot;
    if (stat("/", &boot) == 0 && boot.st_dev != st.st_dev &&
        lens_uuid_for_device(boot.st_dev, out, size, device_out)) {
        *event_id_out = current;
        return 1;
    }
    return 0;
}

static void lens_discard_callback(ConstFSEventStreamRef stream, void *info, size_t count,
                                  void *paths, const FSEventStreamEventFlags flags[],
                                  const FSEventStreamEventId ids[]) {
    (void)stream; (void)info; (void)count; (void)paths; (void)flags; (void)ids;
}

/// Drains events the daemon is still holding for `path`'s volume, so a marker
/// captured afterwards reflects them. Without this, events generated just
/// before the marker can be persisted with a later id and replayed as if they
/// were new.
void lens_flush_events(const char *path, double settle_seconds) {
    CFStringRef text = CFStringCreateWithCString(NULL, path, kCFStringEncodingUTF8);
    if (!text) return;
    CFArrayRef paths = CFArrayCreate(NULL, (const void **)&text, 1, &kCFTypeArrayCallBacks);
    CFRelease(text);
    if (!paths) return;
    FSEventStreamContext context = {0, NULL, NULL, NULL, NULL};
    FSEventStreamRef stream = FSEventStreamCreate(NULL, lens_discard_callback, &context, paths,
                                                 kFSEventStreamEventIdSinceNow, 0.0,
                                                 kFSEventStreamCreateFlagFileEvents);
    CFRelease(paths);
    if (!stream) return;
    CFRunLoopRef loop = CFRunLoopGetCurrent();
    FSEventStreamScheduleWithRunLoop(stream, loop, kCFRunLoopDefaultMode);
    if (FSEventStreamStart(stream)) {
        FSEventStreamFlushSync(stream);
        double settle = CFAbsoluteTimeGetCurrent() + settle_seconds;
        while (CFAbsoluteTimeGetCurrent() < settle) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, true);
        }
        FSEventStreamStop(stream);
    }
    FSEventStreamInvalidate(stream);
    FSEventStreamRelease(stream);
}

/// Replays the journal for `path` from `since`. On success returns 0 and fills
/// `out` with the changed paths and their flags (the caller frees with
/// lens_replay_free). History is only trusted once HistoryDone arrived; the
/// flush plus settle makes changes made a moment before the call visible.
/// Returns -1 when the journal cannot prove anything, which forces a full scan.
int lens_replay_changes(const char *path, uint64_t since, double settle_seconds,
                        lens_replay *out) {
    if (since == 0) return -1;
    memset(out, 0, sizeof *out);
    out->since = since;
    CFStringRef text = CFStringCreateWithCString(NULL, path, kCFStringEncodingUTF8);
    if (!text) return -1;
    CFArrayRef paths = CFArrayCreate(NULL, (const void **)&text, 1, &kCFTypeArrayCallBacks);
    CFRelease(text);
    if (!paths) return -1;

    FSEventStreamContext context = {0, out, NULL, NULL, NULL};
    FSEventStreamRef stream = FSEventStreamCreate(NULL, lens_replay_callback, &context, paths,
                                                 (FSEventStreamEventId)since, 0.0,
                                                 kFSEventStreamCreateFlagFileEvents |
                                                 kFSEventStreamCreateFlagWatchRoot);
    CFRelease(paths);
    if (!stream) return -1;

    CFRunLoopRef loop = CFRunLoopGetCurrent();
    FSEventStreamScheduleWithRunLoop(stream, loop, kCFRunLoopDefaultMode);
    if (!FSEventStreamStart(stream)) {
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
        return -1;
    }

    double deadline = CFAbsoluteTimeGetCurrent() + 1.5;
    while (!out->history_done && !out->unusable && CFAbsoluteTimeGetCurrent() < deadline) {
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, true);
    }
    if (out->history_done && !out->unusable) {
        // Delivery lags the syscall that caused it. FlushSync waits until
        // every event that has already happened is reported, so a write made
        // just before this run is not mistaken for "nothing changed".
        FSEventStreamFlushSync(stream);
        double settle = CFAbsoluteTimeGetCurrent() + settle_seconds;
        while (!out->unusable && CFAbsoluteTimeGetCurrent() < settle) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, true);
        }
    }

    FSEventStreamStop(stream);
    FSEventStreamInvalidate(stream);
    FSEventStreamRelease(stream);

    if (out->unusable) {
        lens_replay_free(out);
        return -2;
    }
    if (!out->history_done) {
        lens_replay_free(out);
        return -3;
    }
    return 0;
}

size_t lens_replay_count(const lens_replay *replay) { return replay->count; }
const char *lens_replay_path(const lens_replay *replay, size_t index) {
    return index < replay->count ? replay->paths[index] : NULL;
}
uint32_t lens_replay_flags(const lens_replay *replay, size_t index) {
    return index < replay->count ? replay->flags[index] : 0;
}

void lens_replay_free(lens_replay *replay) {
    for (size_t i = 0; i < replay->count; i++) free(replay->paths[i]);
    free(replay->paths);
    free(replay->flags);
    replay->paths = NULL;
    replay->flags = NULL;
    replay->count = 0;
    replay->capacity = 0;
}
