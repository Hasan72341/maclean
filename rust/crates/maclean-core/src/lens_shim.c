// Small C shim in front of FSEvents so the Rust side never redeclares symbols
// that monitor_engine.rs already binds. Only what the lens cache needs.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <CoreServices/CoreServices.h>

typedef struct {
    char **paths;
    size_t count;
    size_t capacity;
    int unusable;
    int history_done;
} lens_replay;

void lens_replay_free(lens_replay *replay);

static void lens_replay_push(lens_replay *out, const char *path) {
    if (!path) return;
    if (out->count == out->capacity) {
        size_t next = out->capacity ? out->capacity * 2 : 64;
        char **grown = realloc(out->paths, next * sizeof(char *));
        if (!grown) { out->unusable = 1; return; }
        out->paths = grown;
        out->capacity = next;
    }
    out->paths[out->count] = strdup(path);
    if (out->paths[out->count]) out->count++;
    else out->unusable = 1;
}

static void lens_replay_callback(ConstFSEventStreamRef stream, void *info, size_t count,
                                 void *paths, const FSEventStreamEventFlags flags[],
                                 const FSEventStreamEventId ids[]) {
    (void)stream; (void)ids;
    lens_replay *out = (lens_replay *)info;
    // Without kFSEventStreamCreateFlagUseCFTypes the paths are a plain
    // array of C strings, not a CFArray.
    char **list = (char **)paths;
    for (size_t i = 0; i < count; i++) {
        FSEventStreamEventFlags flag = flags[i];
        if (flag & (kFSEventStreamEventFlagMustScanSubDirs |
                    kFSEventStreamEventFlagUserDropped |
                    kFSEventStreamEventFlagKernelDropped |
                    kFSEventStreamEventFlagEventIdsWrapped |
                    kFSEventStreamEventFlagRootChanged)) {
            out->unusable = 1;
        }
        if (flag & kFSEventStreamEventFlagHistoryDone) { out->history_done = 1; continue; }
        lens_replay_push(out, list[i]);
    }
}

/// Copies the volume UUID for the device holding `path`. Writes at most `size`
/// bytes; returns 1 on success.
int lens_volume_uuid(const char *path, char *out, size_t size) {
    struct stat st;
    if (stat(path, &st) != 0) return 0;
    CFUUIDRef uuid = FSEventsCopyUUIDForDevice(st.st_dev);
    if (!uuid) return 0;
    CFStringRef text = CFUUIDCreateString(NULL, uuid);
    int ok = 0;
    if (text) {
        ok = CFStringGetCString(text, out, (CFIndex)size, kCFStringEncodingUTF8) ? 1 : 0;
        CFRelease(text);
    }
    CFRelease(uuid);
    return ok;
}

/// Last event id recorded for the device before now; 0 when the journal has
/// nothing.
uint64_t lens_last_event_id(const char *path) {
    struct stat st;
    if (stat(path, &st) != 0) return 0;
    return FSEventsGetLastEventIdForDeviceBeforeTime(st.st_dev, CFAbsoluteTimeGetCurrent());
}

/// Replays the journal for `path` from `since`. On success returns 0 and fills
/// `out` (the caller frees with lens_replay_free). Returns -1 when the journal
/// cannot prove anything, which forces a full scan.
int lens_replay_changes(const char *path, uint64_t since, lens_replay *out) {
    if (since == 0) return -1;
    memset(out, 0, sizeof *out);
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

    dispatch_queue_t queue = dispatch_queue_create("maclean.lens.replay", NULL);
    if (!queue) { FSEventStreamRelease(stream); return -1; }
    FSEventStreamSetDispatchQueue(stream, queue);
    if (!FSEventStreamStart(stream)) {
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
        return -1;
    }
    // Poll until the replay reports the end of the journal; FlushSync is not
    // safe with a dispatch-queue-scheduled stream.
    for (int waited = 0; waited < 500 && !out->history_done && !out->unusable; waited++) {
        usleep(10000);
    }
    FSEventStreamStop(stream);
    FSEventStreamInvalidate(stream);
    FSEventStreamRelease(stream);

    if (out->unusable || !out->history_done) {
        lens_replay_free(out);
        return -1;
    }
    return 0;
}

size_t lens_replay_count(const lens_replay *replay) { return replay->count; }
const char *lens_replay_path(const lens_replay *replay, size_t index) {
    return index < replay->count ? replay->paths[index] : NULL;
}

void lens_replay_free(lens_replay *replay) {
    for (size_t i = 0; i < replay->count; i++) free(replay->paths[i]);
    free(replay->paths);
    replay->paths = NULL;
    replay->count = 0;
    replay->capacity = 0;
}
