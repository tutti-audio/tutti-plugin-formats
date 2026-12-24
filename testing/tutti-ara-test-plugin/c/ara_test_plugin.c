/* An independent ARA 2.3 plug-in in C99: the document controller side only (no companion API, no
   CLAP or VST3 shell), compiled from the real ARA headers by the platform's C compiler.

   The plug-in RECORDS what its host sent, in order, before it orders, validates or repairs anything:
   it never refuses a call and never checks a rule, it logs one line per callback and returns. It
   honours the `structSize` of every struct the host hands it: a field is read only when
   `offset + size <= structSize` (stricter than ARA_IMPLEMENTS_FIELD), otherwise the log prints `n/a`.

   Before a controller exists it is configured through the `ara_test_set_*` calls below (the factory, the
   struct sizes, what a create answers, which slots are missing): an archive needs a controller. Once there
   is one, what it does is configured only by the archive the host restores into it (see "the archive").

   Plug-in refs it hands out are `(kind << 16) | serial`, pointer-sized: kind 1 musical context, 2
   region sequence, 3 audio source, 4 audio modification, 5 playback region; the serial counts per
   kind from 1 (a clone of a modification continues the modification serial). In a `create...` line
   `ref=` is the HOST ref the host sent; in an `update...`, `destroy...` or other line it is the
   PLUG-IN ref the host named.

   State is global and single-threaded: every function may be called from any thread, one at a time. */
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ARAInterface.h"

/* ---- the log ---- */
#define LOG_MAX 4096
#define LOG_WIDTH 512
static char log_lines[LOG_MAX][LOG_WIDTH];
static size_t log_count, log_lost;

typedef struct { char b[LOG_WIDTH]; size_t n; } Line;

static void app(Line *l, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vsnprintf(l->b + l->n, sizeof l->b - l->n, fmt, ap);
    va_end(ap);
    if (r > 0) {
        l->n += (size_t)r;
        if (l->n >= sizeof l->b) l->n = sizeof l->b - 1;
    }
}
static Line begin(const char *name) { Line l; l.n = 0; l.b[0] = 0; app(&l, "%s", name); return l; }
static void emit(const Line *l)
{
    if (log_count < LOG_MAX) { memcpy(log_lines[log_count], l->b, l->n + 1); ++log_count; }
    else ++log_lost;
}
static void just(const char *name) { Line l = begin(name); emit(&l); }

/* `p->member` only when the struct the host wrote covers all of it. */
#define HAS(p, T, m) ((p) && (p)->structSize >= offsetof(T, m) + sizeof(((T *)0)->m))
#define GET(p, T, m, dflt) (HAS(p, T, m) ? (p)->m : (dflt))

static void f_s(Line *l, const char *k, int has, const char *s)
{
    if (!has) app(l, " %s=n/a", k); else if (!s) app(l, " %s=NULL", k); else app(l, " %s=%s", k, s);
}
static void f_i(Line *l, const char *k, int has, long long v)
{
    if (!has) app(l, " %s=n/a", k); else app(l, " %s=%lld", k, v);
}
static void f_r(Line *l, const char *k, int has, const void *ref)
{
    if (!has) app(l, " %s=n/a", k); else app(l, " %s=0x%zx", k, (size_t)(uintptr_t)ref);
}
static void f_g(Line *l, const char *k, int has, double v)
{
    if (!has) app(l, " %s=n/a", k); else app(l, " %s=%.17g", k, v);
}
static void f_size(Line *l, const void *p, size_t size)
{
    if (!p) app(l, " struct_size=n/a"); else app(l, " struct_size=%zu", size);
}
static void f_color(Line *l, int has, const ARAColor *c)
{
    if (!has) app(l, " color=n/a");
    else if (!c) app(l, " color=none");
    else { float r = c->r, g = c->g, b = c->b; app(l, " color=%.9g,%.9g,%.9g", (double)r, (double)g, (double)b); }
}
static void f_range(Line *l, const ARAContentTimeRange *r)
{
    if (!r) app(l, " range=NULL");
    else { double s = r->start, d = r->duration; app(l, " range=%.17g,%.17g", s, d); }
}
static void f_pair(Line *l, const char *k, int h1, double a, int h2, double b)
{
    app(l, " %s=", k);
    if (h1) app(l, "%.17g", a); else app(l, "n/a");
    app(l, ",");
    if (h2) app(l, "%.17g", b); else app(l, "n/a");
}

/* ---- configuration and seen state ---- */
enum { K_CONTROLLER = 0, K_MC = 1, K_RS = 2, K_AS = 3, K_AM = 4, K_PR = 5, K_COUNT = 6 };
#define MAX_REFS 1024
#define MAX_MISSING 64
#define MAX_QUEUE 256
#define MAX_ALGORITHMS 8

typedef struct {
    ARAAPIGeneration low, high;
    ARAPlaybackTransformationFlags flags;
    ARASize factory_size, dc_size;
    int create_mode[K_COUNT];
    char missing[MAX_MISSING][64];
    size_t missing_count;
    int hold_readers;
    int keep_readers;
    /* The companion shells' bind: 0 normal, 1 NULL, 2 an interface for a known, unassigned role, 3 no playback
       renderer interface though assigned, 4 a `structSize` below the first revision's, 5 a `structSize`
       that ends before the roles. */
    int bind_mode;
    /* What `getPlaybackRegionHeadAndTailTime` answers. */
    double head, tail;
    /* `supportsStoringAudioFileChunks` is false when set (the factory says no). */
    int chunks_off;
    /* The audio file chunk: the `documentArchiveID` it answers (empty: the first compatible id), its
       `openAutomatically`, and whether it answers false. */
    char chunk_id[96];
    int chunk_open, chunk_fail;
    /* `isAudioModificationPreservingAudioSourceSignal`, by the modification's serial. */
    unsigned char preserving[MAX_REFS];
    /* The processing algorithms: the count `getProcessingAlgorithmsCount` answers, each one's id and name and
       how its properties are answered (0 well formed, 1 NULL, 2 a `structSize` below the first revision's, 3 a
       NULL name), and the algorithm each audio source uses by its serial (a request sets it). */
    int alg_count;
    struct { char id[64]; char name[64]; int mode; } alg[MAX_ALGORITHMS];
    int alg_of[MAX_REFS];
    /* What `isLicensedForCapabilities` answers. */
    int licensed;
    /* What `getFactory` answers: 0 the factory, 1 NULL, 2 another factory. */
    int get_factory_mode;
} Config;
static Config cfg;

enum { N_ANALYSIS, N_SOURCE, N_MODIFICATION, N_REGION, N_DOCUMENT };
typedef struct { int kind; uintptr_t host_ref; int arg; double a, b; int flags; } Queued;
static Queued queue[MAX_QUEUE];
static size_t queue_count;

static unsigned init_count, uninit_count;
/* Whether the plug-in is between `beginEditing` and `endEditing`. */
static int in_edit;
static ARASize seen_config_size;
static ARAAPIGeneration seen_generation;
static ARAAssertFunction *assert_cell;
#define MAX_HELD 8
/* The readers this plug-in holds when `hold_readers` is on: one per source whose access it was told to enable. */
static struct { uintptr_t source; uintptr_t reader; } held[MAX_HELD];
static unsigned serials[K_COUNT];
static uintptr_t host_refs[K_COUNT][MAX_REFS];

/* The host's tables as of the controller's creation: copies cut at each `structSize`, zero beyond,
   so a slot the host's struct does not cover reads as absent. `size[]` is the structSize the host
   wrote; `present[]` is whether the host gave that table. */
enum { T_INSTANCE, T_AUDIO, T_ARCHIVING, T_CONTENT, T_MODEL_UPDATE, T_PLAYBACK, T_COUNT };
static struct {
    ARADocumentControllerHostInstance instance;
    ARAAudioAccessControllerInterface audio;
    ARAArchivingControllerInterface archiving;
    ARAContentAccessControllerInterface content;
    ARAModelUpdateControllerInterface model_update;
    ARAPlaybackControllerInterface playback;
    ARASize size[T_COUNT];
    int present[T_COUNT];
} H;

static char script[8192];
static size_t script_len;
static uintptr_t stashed_archive_ref;
static long overread_length;
typedef struct { int subject; unsigned serial; int type, available, grade, incomplete; long events, bad; } ContentRow;
static ContentRow rows[32];
static size_t row_count;
static struct { int live; int type; long events, bad; } content_readers[16];

typedef struct { int kind; unsigned serial; int type, has_range; double start, duration; } HostRead;
#define MAX_HOST_READS 16
static HostRead host_reads[MAX_HOST_READS];
static size_t host_read_count;

static unsigned inst_count;
static volatile long head_tail_calls;
static volatile long head_tail_hold;   /* nonzero: a head/tail call waits until it is cleared */
static volatile long head_tail_inside; /* calls between their entry and their exit */
static int ready;
static void reset_state(void)
{
    memset(&cfg, 0, sizeof cfg);
    cfg.low = kARAAPIGeneration_2_0_Final;
    cfg.high = kARAAPIGeneration_2_3_Final;
    cfg.flags = kARAPlaybackTransformationTimestretch | kARAPlaybackTransformationTimestretchReflectingTempo
                | kARAPlaybackTransformationContentBasedFades;
    memset(queue, 0, sizeof queue); queue_count = 0;
    init_count = uninit_count = 0; in_edit = 0;
    seen_config_size = 0; seen_generation = 0; assert_cell = 0;
    memset(serials, 0, sizeof serials);
    memset(held, 0, sizeof held);
    memset(host_refs, 0, sizeof host_refs);
    memset(&H, 0, sizeof H);
    log_count = 0; log_lost = 0;
    memset(script, 0, sizeof script); script_len = 0; stashed_archive_ref = 0; overread_length = 0;
    memset(rows, 0, sizeof rows); row_count = 0; host_read_count = 0;
    memset(content_readers, 0, sizeof content_readers);
    inst_count = 0; head_tail_calls = 0; head_tail_hold = 0; head_tail_inside = 0;
    ready = 1;
}
static void ensure(void) { if (!ready) reset_state(); }

static const void *make_ref(int kind, unsigned serial)
{
    return (const void *)(uintptr_t)(((uintptr_t)kind << 16) | serial);
}
/* Counts the create, records the host ref, and answers the plug-in ref the configured mode allows. */
static const void *new_ref(int kind, const void *host_ref)
{
    unsigned serial = ++serials[kind];
    if (serial < MAX_REFS) host_refs[kind][serial] = (uintptr_t)host_ref;
    if (cfg.create_mode[kind] == 1) return 0;
    if (cfg.create_mode[kind] == 2) return (const void *)(intptr_t)-1;
    return make_ref(kind, serial);
}

/* ---- calls into the host ---- */
static void *pick(uintptr_t cref, void *real) { return cref ? (void *)cref : real; }

static void hold_create(const void *source)
{
    unsigned serial = (unsigned)((uintptr_t)source & 0xFFFF);
    if (!cfg.hold_readers || serial == 0 || serial >= MAX_REFS || !H.present[T_AUDIO]
        || !H.audio.createAudioReaderForSource) return;
    for (int i = 0; i < MAX_HELD; ++i)
        if (!held[i].reader) {
            held[i].source = (uintptr_t)source;
            held[i].reader = (uintptr_t)H.audio.createAudioReaderForSource(
                H.instance.audioAccessControllerHostRef, (ARAAudioSourceHostRef)host_refs[3][serial], cfg.hold_readers == 2 ? kARATrue : kARAFalse);
            return;
        }
}
static void hold_destroy(const void *source)
{
    if (!H.present[T_AUDIO] || !H.audio.destroyAudioReader) return;
    for (int i = 0; i < MAX_HELD; ++i)
        if (held[i].reader && held[i].source == (uintptr_t)source) {
            H.audio.destroyAudioReader(H.instance.audioAccessControllerHostRef, (ARAAudioReaderHostRef)held[i].reader);
            held[i].reader = 0;
        }
}

static void fire(uintptr_t cref, int kind, uintptr_t host_ref, int arg, double a, double b, int flags)
{
    if (!H.present[T_MODEL_UPDATE]) return;
    const ARAModelUpdateControllerInterface *m = &H.model_update;
    ARAModelUpdateControllerHostRef ref =
        (ARAModelUpdateControllerHostRef)pick(cref, (void *)H.instance.modelUpdateControllerHostRef);
    ARAContentTimeRange range; range.start = a; range.duration = b;
    const ARAContentTimeRange *r = arg ? &range : 0;
    switch (kind) {
    case N_ANALYSIS:
        if (m->notifyAudioSourceAnalysisProgress)
            m->notifyAudioSourceAnalysisProgress(ref, (ARAAudioSourceHostRef)host_ref, arg, (float)a);
        break;
    case N_SOURCE:
        if (m->notifyAudioSourceContentChanged)
            m->notifyAudioSourceContentChanged(ref, (ARAAudioSourceHostRef)host_ref, r, flags);
        break;
    case N_MODIFICATION:
        if (m->notifyAudioModificationContentChanged)
            m->notifyAudioModificationContentChanged(ref, (ARAAudioModificationHostRef)host_ref, r, flags);
        break;
    case N_REGION:
        if (m->notifyPlaybackRegionContentChanged)
            m->notifyPlaybackRegionContentChanged(ref, (ARAPlaybackRegionHostRef)host_ref, r, flags);
        break;
    case N_DOCUMENT:
        if (m->notifyDocumentDataChanged) m->notifyDocumentDataChanged(ref);
        break;
    }
}

/* ---- the document controller interface ---- */
static const ARAFactory *the_factory(void);

static void ARA_CALL dc_destroyDocumentController(ARADocumentControllerRef c) { (void)c; just("destroyDocumentController"); }
static ARAFactory other_factory;
static const ARAFactory *ARA_CALL dc_getFactory(ARADocumentControllerRef c)
{
    (void)c;
    just("getFactory");
    /* Mode 1 answers NULL, mode 2 another factory than the one that made the controller. */
    return cfg.get_factory_mode == 1 ? 0 : cfg.get_factory_mode == 2 ? &other_factory : the_factory();
}
static void run_host_reads(void);
static void ARA_CALL dc_beginEditing(ARADocumentControllerRef c) { (void)c; in_edit = 1; just("beginEditing"); }
static void ARA_CALL dc_endEditing(ARADocumentControllerRef c) { (void)c; run_host_reads(); in_edit = 0; just("endEditing"); }
static void ARA_CALL dc_notifyModelUpdates(ARADocumentControllerRef c)
{
    (void)c;
    just("notifyModelUpdates");
    /* The queued notifications fire in order from inside this callback, then the queue is empty. */
    size_t n = queue_count;
    queue_count = 0;
    for (size_t i = 0; i < n; ++i) {
        Queued q = queue[i];
        fire(0, q.kind, q.host_ref, q.arg, q.a, q.b, q.flags);
    }
}
static ARABool ARA_CALL dc_beginRestoringDocumentFromArchive(ARADocumentControllerRef c, ARAArchiveReaderHostRef r)
{ (void)c; (void)r; just("beginRestoringDocumentFromArchive"); return kARAFalse; }
static ARABool ARA_CALL dc_endRestoringDocumentFromArchive(ARADocumentControllerRef c, ARAArchiveReaderHostRef r)
{ (void)c; (void)r; just("endRestoringDocumentFromArchive"); return kARAFalse; }
static ARABool ARA_CALL dc_storeDocumentToArchive(ARADocumentControllerRef c, ARAArchiveWriterHostRef w)
{ (void)c; (void)w; just("storeDocumentToArchive"); return kARAFalse; }
static void ARA_CALL dc_updateDocumentProperties(ARADocumentControllerRef c, const ARADocumentProperties *p)
{
    (void)c;
    Line l = begin("updateDocumentProperties");
    f_s(&l, "name", HAS(p, ARADocumentProperties, name), GET(p, ARADocumentProperties, name, 0));
    emit(&l);
}

/* Musical context. */
static void log_mc(const char *what, const void *ref, const ARAMusicalContextProperties *p)
{
    Line l = begin(what);
    f_r(&l, "ref", 1, ref);
    f_s(&l, "name", HAS(p, ARAMusicalContextProperties, name), GET(p, ARAMusicalContextProperties, name, 0));
    f_i(&l, "order", HAS(p, ARAMusicalContextProperties, orderIndex), GET(p, ARAMusicalContextProperties, orderIndex, 0));
    f_color(&l, HAS(p, ARAMusicalContextProperties, color), GET(p, ARAMusicalContextProperties, color, 0));
    f_size(&l, p, p ? p->structSize : 0);
    emit(&l);
}
static ARAMusicalContextRef ARA_CALL dc_createMusicalContext(ARADocumentControllerRef c, ARAMusicalContextHostRef h,
                                                             const ARAMusicalContextProperties *p)
{ (void)c; log_mc("createMusicalContext", h, p); return (ARAMusicalContextRef)new_ref(K_MC, h); }
static void ARA_CALL dc_updateMusicalContextProperties(ARADocumentControllerRef c, ARAMusicalContextRef m,
                                                       const ARAMusicalContextProperties *p)
{ (void)c; log_mc("updateMusicalContextProperties", m, p); }
static void ARA_CALL dc_updateMusicalContextContent(ARADocumentControllerRef c, ARAMusicalContextRef m,
                                                    const ARAContentTimeRange *range, ARAContentUpdateFlags flags)
{
    (void)c;
    Line l = begin("updateMusicalContextContent");
    f_r(&l, "ref", 1, m); f_range(&l, range); f_i(&l, "flags", 1, flags);
    emit(&l);
}
static void ARA_CALL dc_destroyMusicalContext(ARADocumentControllerRef c, ARAMusicalContextRef m)
{ (void)c; Line l = begin("destroyMusicalContext"); f_r(&l, "ref", 1, m); emit(&l); }

/* Region sequence. */
static void log_rs(const char *what, const void *ref, const ARARegionSequenceProperties *p)
{
    Line l = begin(what);
    f_r(&l, "ref", 1, ref);
    f_r(&l, "context", HAS(p, ARARegionSequenceProperties, musicalContextRef), GET(p, ARARegionSequenceProperties, musicalContextRef, 0));
    f_s(&l, "name", HAS(p, ARARegionSequenceProperties, name), GET(p, ARARegionSequenceProperties, name, 0));
    f_i(&l, "order", HAS(p, ARARegionSequenceProperties, orderIndex), GET(p, ARARegionSequenceProperties, orderIndex, 0));
    f_color(&l, HAS(p, ARARegionSequenceProperties, color), GET(p, ARARegionSequenceProperties, color, 0));
    f_size(&l, p, p ? p->structSize : 0);
    emit(&l);
}
static ARARegionSequenceRef ARA_CALL dc_createRegionSequence(ARADocumentControllerRef c, ARARegionSequenceHostRef h,
                                                             const ARARegionSequenceProperties *p)
{ (void)c; log_rs("createRegionSequence", h, p); return (ARARegionSequenceRef)new_ref(K_RS, h); }
static void ARA_CALL dc_updateRegionSequenceProperties(ARADocumentControllerRef c, ARARegionSequenceRef s,
                                                       const ARARegionSequenceProperties *p)
{ (void)c; log_rs("updateRegionSequenceProperties", s, p); }
static void ARA_CALL dc_destroyRegionSequence(ARADocumentControllerRef c, ARARegionSequenceRef s)
{ (void)c; Line l = begin("destroyRegionSequence"); f_r(&l, "ref", 1, s); emit(&l); }

/* Audio source. */
static void log_as(const char *what, const void *ref, const ARAAudioSourceProperties *p)
{
#define AS(m) HAS(p, ARAAudioSourceProperties, m), GET(p, ARAAudioSourceProperties, m, 0)
    Line l = begin(what);
    f_r(&l, "ref", 1, ref);
    f_s(&l, "name", AS(name));
    f_s(&l, "persistentID", AS(persistentID));
    f_i(&l, "sampleCount", AS(sampleCount));
    f_g(&l, "sampleRate", AS(sampleRate));
    f_i(&l, "channels", AS(channelCount));
    f_i(&l, "merits64", HAS(p, ARAAudioSourceProperties, merits64BitSamples),
        GET(p, ARAAudioSourceProperties, merits64BitSamples, 0) != 0);
    f_i(&l, "arrangementType", AS(channelArrangementDataType));
    f_i(&l, "arrangementNull", HAS(p, ARAAudioSourceProperties, channelArrangement),
        GET(p, ARAAudioSourceProperties, channelArrangement, 0) == 0);
    f_size(&l, p, p ? p->structSize : 0);
    emit(&l);
    /* What the arrangement data holds, read as its type says: a VST 3 speaker arrangement (a 64-bit word), a CLAP
       channel map (one byte per channel), a CLAP ambisonic configuration (two 32-bit words) or a Core Audio layout. */
    if (HAS(p, ARAAudioSourceProperties, channelArrangement) && p->channelArrangement) {
        Line d = begin("arrangementData"); f_r(&d, "ref", 1, ref);
        const unsigned char *data = p->channelArrangement;
        if (p->channelArrangementDataType == kARAChannelArrangementVST3SpeakerArrangement) {
            uint64_t v; memcpy(&v, data, sizeof v);
            app(&d, " vst3=%llu", (unsigned long long)v);
        } else if (p->channelArrangementDataType == kARAChannelArrangementCLAPChannelMap) {
            app(&d, " map=");
            for (ARAInt32 i = 0; i < p->channelCount; ++i) app(&d, "%s%u", i ? "," : "", (unsigned)data[i]);
        } else if (p->channelArrangementDataType == kARAChannelArrangementCLAPAmbisonicInfo) {
            uint32_t w[2]; memcpy(w, data, sizeof w);
            app(&d, " ambisonic=%u,%u aligned=%d", (unsigned)w[0], (unsigned)w[1], (int)(((uintptr_t)data & 3) == 0));
        } else if (p->channelArrangementDataType == kARAChannelArrangementCoreAudioChannelLayout) {
            /* AudioChannelLayout: the tag, the bitmap and the number of descriptions. */
            uint32_t w[3]; memcpy(w, data, sizeof w);
            app(&d, " layout=%u,%u,%u aligned=%d", (unsigned)w[0], (unsigned)w[1], (unsigned)w[2], (int)(((uintptr_t)data & 3) == 0));
        }
        emit(&d);
    }
#undef AS
}
static ARAAudioSourceRef ARA_CALL dc_createAudioSource(ARADocumentControllerRef c, ARAAudioSourceHostRef h,
                                                       const ARAAudioSourceProperties *p)
{ (void)c; log_as("createAudioSource", h, p); return (ARAAudioSourceRef)new_ref(K_AS, h); }
static void ARA_CALL dc_updateAudioSourceProperties(ARADocumentControllerRef c, ARAAudioSourceRef s,
                                                    const ARAAudioSourceProperties *p)
{ (void)c; log_as("updateAudioSourceProperties", s, p); }
static void ARA_CALL dc_updateAudioSourceContent(ARADocumentControllerRef c, ARAAudioSourceRef s,
                                                 const ARAContentTimeRange *range, ARAContentUpdateFlags flags)
{
    (void)c;
    Line l = begin("updateAudioSourceContent");
    f_r(&l, "ref", 1, s); f_range(&l, range); f_i(&l, "flags", 1, flags);
    emit(&l);
}
static void ARA_CALL dc_enableAudioSourceSamplesAccess(ARADocumentControllerRef c, ARAAudioSourceRef s, ARABool enable)
{
    Line l = begin("enableAudioSourceSamplesAccess"); (void)c;
    f_r(&l, "ref", 1, s); f_i(&l, "enable", 1, enable != 0); emit(&l);
    if (enable) hold_create(s); else if (!cfg.keep_readers) hold_destroy(s);
}
static void ARA_CALL dc_deactivateAudioSourceForUndoHistory(ARADocumentControllerRef c, ARAAudioSourceRef s, ARABool d)
{ (void)c; Line l = begin("deactivateAudioSourceForUndoHistory"); f_r(&l, "ref", 1, s); f_i(&l, "deactivate", 1, d != 0); emit(&l); }
static void ARA_CALL dc_destroyAudioSource(ARADocumentControllerRef c, ARAAudioSourceRef s)
{ (void)c; Line l = begin("destroyAudioSource"); f_r(&l, "ref", 1, s); emit(&l); hold_destroy(s); }

/* Audio modification. */
static void log_am_tail(Line *l, const ARAAudioModificationProperties *p)
{
    f_s(l, "name", HAS(p, ARAAudioModificationProperties, name), GET(p, ARAAudioModificationProperties, name, 0));
    f_s(l, "persistentID", HAS(p, ARAAudioModificationProperties, persistentID), GET(p, ARAAudioModificationProperties, persistentID, 0));
}
static ARAAudioModificationRef ARA_CALL dc_createAudioModification(ARADocumentControllerRef c, ARAAudioSourceRef s,
                                                                   ARAAudioModificationHostRef h,
                                                                   const ARAAudioModificationProperties *p)
{
    (void)c;
    Line l = begin("createAudioModification");
    f_r(&l, "ref", 1, h); f_r(&l, "source", 1, s); log_am_tail(&l, p); f_size(&l, p, p ? p->structSize : 0);
    emit(&l);
    return (ARAAudioModificationRef)new_ref(K_AM, h);
}
static ARAAudioModificationRef ARA_CALL dc_cloneAudioModification(ARADocumentControllerRef c, ARAAudioModificationRef from,
                                                                  ARAAudioModificationHostRef h,
                                                                  const ARAAudioModificationProperties *p)
{
    (void)c;
    Line l = begin("cloneAudioModification");
    f_r(&l, "ref", 1, h); f_r(&l, "from", 1, from); log_am_tail(&l, p);
    emit(&l);
    return (ARAAudioModificationRef)new_ref(K_AM, h);
}
static void ARA_CALL dc_updateAudioModificationProperties(ARADocumentControllerRef c, ARAAudioModificationRef m,
                                                          const ARAAudioModificationProperties *p)
{
    (void)c;
    Line l = begin("updateAudioModificationProperties");
    f_r(&l, "ref", 1, m); log_am_tail(&l, p);
    emit(&l);
}
static void ARA_CALL dc_deactivateAudioModificationForUndoHistory(ARADocumentControllerRef c, ARAAudioModificationRef m, ARABool d)
{ (void)c; Line l = begin("deactivateAudioModificationForUndoHistory"); f_r(&l, "ref", 1, m); f_i(&l, "deactivate", 1, d != 0); emit(&l); }
static void ARA_CALL dc_destroyAudioModification(ARADocumentControllerRef c, ARAAudioModificationRef m)
{ (void)c; Line l = begin("destroyAudioModification"); f_r(&l, "ref", 1, m); emit(&l); }

/* Playback region. `modification` is n/a on an update: the call does not carry it. */
static void log_pr(const char *what, const void *ref, const void *modification, int has_modification,
                   const ARAPlaybackRegionProperties *p)
{
#define PR(m) HAS(p, ARAPlaybackRegionProperties, m)
#define PRG(m) GET(p, ARAPlaybackRegionProperties, m, 0)
    Line l = begin(what);
    f_r(&l, "ref", 1, ref);
    f_r(&l, "modification", has_modification, modification);
    f_r(&l, "sequence", PR(regionSequenceRef), PRG(regionSequenceRef));
    f_r(&l, "musicalContext", PR(musicalContextRef), PRG(musicalContextRef));
    f_i(&l, "flags", PR(transformationFlags), PRG(transformationFlags));
    f_pair(&l, "mod", PR(startInModificationTime), PRG(startInModificationTime),
           PR(durationInModificationTime), PRG(durationInModificationTime));
    f_pair(&l, "play", PR(startInPlaybackTime), PRG(startInPlaybackTime),
           PR(durationInPlaybackTime), PRG(durationInPlaybackTime));
    f_s(&l, "name", PR(name), PRG(name));
    f_color(&l, PR(color), PRG(color));
    f_size(&l, p, p ? p->structSize : 0);
    emit(&l);
#undef PR
#undef PRG
}
static ARAPlaybackRegionRef ARA_CALL dc_createPlaybackRegion(ARADocumentControllerRef c, ARAAudioModificationRef m,
                                                             ARAPlaybackRegionHostRef h,
                                                             const ARAPlaybackRegionProperties *p)
{ (void)c; log_pr("createPlaybackRegion", h, m, 1, p); return (ARAPlaybackRegionRef)new_ref(K_PR, h); }
static void ARA_CALL dc_updatePlaybackRegionProperties(ARADocumentControllerRef c, ARAPlaybackRegionRef r,
                                                       const ARAPlaybackRegionProperties *p)
{ (void)c; log_pr("updatePlaybackRegionProperties", r, 0, 0, p); }
static void ARA_CALL dc_destroyPlaybackRegion(ARADocumentControllerRef c, ARAPlaybackRegionRef r)
{ (void)c; Line l = begin("destroyPlaybackRegion"); f_r(&l, "ref", 1, r); emit(&l); }

/* A plug-in may be asked this from a render thread, so it logs nothing, takes no lock and only counts. */
#if defined(_MSC_VER)
#include <intrin.h>
#define COUNT_UP(p) _InterlockedIncrement((volatile long *)(p))
#define COUNT_DOWN(p) _InterlockedDecrement((volatile long *)(p))
#define LOAD(p) _InterlockedOr((volatile long *)(p), 0)
#define STORE(p, v) _InterlockedExchange((volatile long *)(p), (v))
#else
#define COUNT_UP(p) __atomic_fetch_add((p), 1, __ATOMIC_RELAXED)
#define COUNT_DOWN(p) __atomic_fetch_sub((p), 1, __ATOMIC_RELEASE)
#define LOAD(p) __atomic_load_n((p), __ATOMIC_ACQUIRE)
#define STORE(p, v) __atomic_store_n((p), (v), __ATOMIC_RELEASE)
#endif
static void ARA_CALL dc_getPlaybackRegionHeadAndTailTime(ARADocumentControllerRef c, ARAPlaybackRegionRef r,
                                                         ARATimeDuration *head, ARATimeDuration *tail)
{
    (void)c; (void)r;
    COUNT_UP(&head_tail_calls);
    COUNT_UP(&head_tail_inside);
    while (LOAD(&head_tail_hold)) { /* held by the test: it is "inside" the plug-in's code */ }
    if (head) *head = cfg.head;
    if (tail) *tail = cfg.tail;
    COUNT_DOWN(&head_tail_inside);
}

/* ---- the archive: the plug-in's state, and the only way to configure it once a controller exists ----

   An archive is `TARA1 <body length>\n` at position 0 and the body at position 32 (the plug-in writes the
   body first and rewinds to write the header, as a chunk-style archive does, so the host's zero-filling of the
   skipped range is visible). The body is a script, one line each:

     keep_readers <0|1>               keeps them when access is disabled, against the header
     hold_readers <0|1>
     notify analysis <source serial> <state> <value>
     notify source|modification|region <serial> <has range> <start> <duration> <flags>
     notify document_data
     content <source|modification|region> <serial> <type> <available> <grade> <events> <bad index> <incomplete>
     overread <n>        after decoding, read n bytes at the end of the archive (a read past the end)
     stash               remember the archive ref (a late call uses it)
     chunk_id <id>       the documentArchiveID `storeAudioSourceToAudioFileChunk` answers
     chunk_open <0|1>    its openAutomatically
     chunk_fail <0|1>    it answers false
     preserving <modification serial> <0|1>   what isAudioModificationPreservingAudioSourceSignal answers
     algorithms <n>      the count getProcessingAlgorithmsCount answers (the default is 0)
     algorithm <index> <id> <name>   that algorithm's persistent id and name
     algorithm_mode <index> <0|1|2|3>   its properties: 0 well formed, 1 NULL, 2 a short structSize, 3 a NULL name
     algorithm_of <source serial> <index>   what getProcessingAlgorithmForAudioSource answers for the source
     licensed <0|1>      what isLicensedForCapabilities answers

   `restore` applies the lines (and keeps the text); `store` writes the kept text back. */
#define SCRIPT_MAX 8192
#define HEADER_ROOM 32
#define MAX_ROWS 32
enum { S_SOURCE = 3, S_MODIFICATION = 4, S_REGION = 5 };

static ContentRow *row_for(const void *ref, int type)
{
    int subject = (int)(((uintptr_t)ref >> 16) & 0xFF);
    unsigned serial = (unsigned)((uintptr_t)ref & 0xFFFF);
    for (size_t i = 0; i < row_count; ++i)
        if (rows[i].subject == subject && rows[i].serial == serial && rows[i].type == type) return &rows[i];
    return 0;
}

static void apply_line(char *line)
{
    char word[32], kind[32];
    int n = 0;
    if (sscanf(line, "%31s%n", word, &n) < 1) return;
    char *rest = line + n;
    if (!strcmp(word, "keep_readers")) {
        int on = 0;
        if (sscanf(rest, "%d", &on) == 1) cfg.keep_readers = on;
    } else if (!strcmp(word, "hold_readers")) {
        int on = 0;
        if (sscanf(rest, "%d", &on) == 1) cfg.hold_readers = on;
    } else if (!strcmp(word, "chunk_id")) {
        if (sscanf(rest, "%95s", cfg.chunk_id) != 1) cfg.chunk_id[0] = 0;
    } else if (!strcmp(word, "chunk_open")) {
        int on = 0;
        if (sscanf(rest, "%d", &on) == 1) cfg.chunk_open = on;
    } else if (!strcmp(word, "chunk_fail")) {
        int on = 0;
        if (sscanf(rest, "%d", &on) == 1) cfg.chunk_fail = on;
    } else if (!strcmp(word, "preserving")) {
        unsigned serial = 0; int on = 0;
        if (sscanf(rest, "%u %d", &serial, &on) == 2 && serial < MAX_REFS) cfg.preserving[serial] = on != 0;
    } else if (!strcmp(word, "algorithms")) {
        int count = 0;
        if (sscanf(rest, "%d", &count) == 1) cfg.alg_count = count;
    } else if (!strcmp(word, "algorithm")) {
        unsigned index = 0;
        char id[64], name[64];
        if (sscanf(rest, "%u %63s %63s", &index, id, name) == 3 && index < MAX_ALGORITHMS) {
            memcpy(cfg.alg[index].id, id, sizeof id); memcpy(cfg.alg[index].name, name, sizeof name);
        }
    } else if (!strcmp(word, "algorithm_mode")) {
        unsigned index = 0; int mode = 0;
        if (sscanf(rest, "%u %d", &index, &mode) == 2 && index < MAX_ALGORITHMS) cfg.alg[index].mode = mode;
    } else if (!strcmp(word, "algorithm_of")) {
        unsigned serial = 0; int index = 0;
        if (sscanf(rest, "%u %d", &serial, &index) == 2 && serial < MAX_REFS) cfg.alg_of[serial] = index;
    } else if (!strcmp(word, "licensed")) {
        int on = 0;
        if (sscanf(rest, "%d", &on) == 1) cfg.licensed = on != 0;
    } else if (!strcmp(word, "notify")) {
        if (sscanf(rest, "%31s%n", kind, &n) < 1) return;
        rest += n;
        Queued q; memset(&q, 0, sizeof q);
        unsigned serial = 0; int has = 0, state = 0, flags = 0; double a = 0, b = 0;
        if (!strcmp(kind, "analysis")) {
            if (sscanf(rest, "%u %d %lf", &serial, &state, &a) != 3) return;
            q.kind = N_ANALYSIS; q.host_ref = host_refs[K_AS][serial < MAX_REFS ? serial : 0]; q.arg = state; q.a = a;
        } else if (!strcmp(kind, "document_data")) {
            q.kind = N_DOCUMENT;
        } else {
            if (sscanf(rest, "%u %d %lf %lf %d", &serial, &has, &a, &b, &flags) != 5) return;
            int k = !strcmp(kind, "source") ? K_AS : !strcmp(kind, "modification") ? K_AM : K_PR;
            q.kind = k == K_AS ? N_SOURCE : k == K_AM ? N_MODIFICATION : N_REGION;
            q.host_ref = host_refs[k][serial < MAX_REFS ? serial : 0]; q.arg = has; q.a = a; q.b = b; q.flags = flags;
        }
        if (queue_count < MAX_QUEUE) queue[queue_count++] = q;
    } else if (!strcmp(word, "host_read")) {
        HostRead h; memset(&h, 0, sizeof h);
        if (sscanf(rest, "%31s %u %d %d %lf %lf", kind, &h.serial, &h.type, &h.has_range, &h.start, &h.duration) != 6) return;
        h.kind = !strcmp(kind, "context") ? K_MC : K_AS;
        if (host_read_count < MAX_HOST_READS) host_reads[host_read_count++] = h;
    } else if (!strcmp(word, "content")) {
        ContentRow r; memset(&r, 0, sizeof r);
        if (sscanf(rest, "%31s %u %d %d %d %ld %ld %d", kind, &r.serial, &r.type, &r.available, &r.grade,
                   &r.events, &r.bad, &r.incomplete) != 8) return;
        r.subject = !strcmp(kind, "source") ? S_SOURCE : !strcmp(kind, "modification") ? S_MODIFICATION : S_REGION;
        if (row_count < MAX_ROWS) rows[row_count++] = r;
    }
}

static void apply_script(const char *text, size_t length)
{
    char line[256];
    size_t start = 0;
    for (size_t i = 0; i <= length; ++i) {
        if (i == length || text[i] == '\n') {
            size_t n = i - start;
            if (n >= sizeof line) n = sizeof line - 1;
            memcpy(line, text + start, n); line[n] = 0;
            if (!strncmp(line, "overread ", 9)) overread_length = atol(line + 9);
            else if (!strcmp(line, "stash")) { /* the ref is stashed by the restore itself */ }
            else apply_line(line);
            start = i + 1;
        }
    }
}

static int has_line(const char *text, size_t length, const char *wanted)
{
    size_t w = strlen(wanted), start = 0;
    for (size_t i = 0; i <= length; ++i)
        if (i == length || text[i] == '\n') {
            if (i - start == w && !memcmp(text + start, wanted, w)) return 1;
            start = i + 1;
        }
    return 0;
}

static void app_filter_ref_list(Line *l, const char *key, int has, size_t count, const void *const *refs)
{
    if (!has) { app(l, " %s=n/a", key); return; }
    app(l, " %s=", key);
    for (size_t i = 0; i < count; ++i) app(l, "%s0x%zx", i ? "," : "", (size_t)(uintptr_t)refs[i]);
    if (!count) app(l, "-");
}
static void app_filter_id_list(Line *l, const char *key, int has, size_t count, const ARAPersistentID *ids,
                               const ARAPersistentID *current)
{
    if (!has) { app(l, " %s=n/a", key); return; }
    app(l, " %s=", key);
    for (size_t i = 0; i < count; ++i)
        app(l, "%s%s>%s", i ? "," : "", ids ? ids[i] : "?", current ? current[i] : "-");
    if (!count) app(l, "-");
}


/* What the plug-in reads of the host's content, from endEditing as the header allows. Each event is logged in
   a form the test computes. */
static void log_host_event(int type, const void *e, int index)
{
    Line l = begin("hostEvent"); f_i(&l, "index", 1, index);
    switch (type) {
    case kARAContentTypeNotes: {
        const ARAContentNote *n = e;
        app(&l, " note f=%g pitch=%d vol=%g start=%g", (double)n->frequency, (int)n->pitchNumber, (double)n->volume, (double)n->startPosition);
        break; }
    case kARAContentTypeTempoEntries: {
        const ARAContentTempoEntry *t = e;
        app(&l, " tempo time=%g quarter=%g", (double)t->timePosition, (double)t->quarterPosition);
        break; }
    case kARAContentTypeBarSignatures: {
        const ARAContentBarSignature *b = e;
        app(&l, " bar %d/%d at=%g", (int)b->numerator, (int)b->denominator, (double)b->position);
        break; }
    case kARAContentTypeStaticTuning: {
        const ARAContentTuning *t = e;
        app(&l, " tuning concert=%g root=%d o1=%g name=%s", (double)t->concertPitchFrequency, (int)t->root, (double)t->tunings[1], t->name ? t->name : "NULL");
        break; }
    case kARAContentTypeKeySignatures: {
        const ARAContentKeySignature *k = e;
        int used = 0; for (int i = 0; i < 12; ++i) used += k->intervals[i] != 0;
        app(&l, " key root=%d used=%d name=%s at=%g", (int)k->root, used, k->name ? k->name : "NULL", (double)k->position);
        break; }
    case kARAContentTypeSheetChords: {
        const ARAContentChord *c = e;
        app(&l, " chord root=%d bass=%d i4=%d name=%s at=%g", (int)c->root, (int)c->bass, (int)c->intervals[4], c->name ? c->name : "NULL", (double)c->position);
        break; }
    }
    emit(&l);
}
static void run_host_reads(void)
{
    if (!host_read_count) return;
    size_t n = host_read_count;
    host_read_count = 0;
    if (!H.present[T_CONTENT]) { just("hostRead content=absent"); return; }
    ARAContentAccessControllerHostRef cref = H.instance.contentAccessControllerHostRef;
    for (size_t i = 0; i < n; ++i) {
        HostRead h = host_reads[i];
        const void *subject = (const void *)host_refs[h.kind][h.serial < MAX_REFS ? h.serial : 0];
        int ctx = h.kind == K_MC;
        Line l = begin("hostRead"); app(&l, " subject=%s#%u type=%d", ctx ? "context" : "source", h.serial, h.type);
        ARABool avail = ctx ? H.content.isMusicalContextContentAvailable(cref, (ARAMusicalContextHostRef)subject, h.type)
                            : H.content.isAudioSourceContentAvailable(cref, (ARAAudioSourceHostRef)subject, h.type);
        app(&l, " available=%d", (int)avail);
        if (avail) {
            int grade = ctx ? (int)H.content.getMusicalContextContentGrade(cref, (ARAMusicalContextHostRef)subject, h.type)
                            : (int)H.content.getAudioSourceContentGrade(cref, (ARAAudioSourceHostRef)subject, h.type);
            app(&l, " grade=%d", grade);
        }
        ARAContentTimeRange range = { h.start, h.duration };
        const ARAContentTimeRange *rp = h.has_range ? &range : 0;
        ARAContentReaderHostRef reader = 0;
        if (avail)
            reader = ctx ? H.content.createMusicalContextContentReader(cref, (ARAMusicalContextHostRef)subject, h.type, rp)
                         : H.content.createAudioSourceContentReader(cref, (ARAAudioSourceHostRef)subject, h.type, rp);
        if (!avail) { emit(&l); continue; }
        if (!reader) { app(&l, " reader=null"); emit(&l); continue; }
        int count = (int)H.content.getContentReaderEventCount(cref, reader);
        app(&l, " events=%d", count);
        emit(&l);
        for (int k = 0; k < count; ++k) {
            const void *e = H.content.getContentReaderDataForEvent(cref, reader, k);
            if (!e) { Line t = begin("hostEvent"); f_i(&t, "index", 1, k); app(&t, " null"); emit(&t); }
            else log_host_event(h.type, e, k);
        }
        H.content.destroyContentReader(cref, reader);
    }
}

static ARABool ARA_CALL dc_restoreObjectsFromArchive(ARADocumentControllerRef c, ARAArchiveReaderHostRef r,
                                                     const ARARestoreObjectsFilter *f)
{
    (void)c;
    Line l = begin("restoreObjectsFromArchive");
    if (!f) app(&l, " filter=none");
    else {
        app(&l, " filter=yes");
        f_i(&l, "doc", HAS(f, ARARestoreObjectsFilter, documentData), GET(f, ARARestoreObjectsFilter, documentData, 0) != 0);
        size_t sn = GET(f, ARARestoreObjectsFilter, audioSourceIDsCount, 0);
        size_t mn = GET(f, ARARestoreObjectsFilter, audioModificationIDsCount, 0);
        app_filter_id_list(&l, "sources", HAS(f, ARARestoreObjectsFilter, audioSourceCurrentIDs), sn,
                           GET(f, ARARestoreObjectsFilter, audioSourceArchiveIDs, 0),
                           GET(f, ARARestoreObjectsFilter, audioSourceCurrentIDs, 0));
        app_filter_id_list(&l, "modifications", HAS(f, ARARestoreObjectsFilter, audioModificationCurrentIDs), mn,
                           GET(f, ARARestoreObjectsFilter, audioModificationArchiveIDs, 0),
                           GET(f, ARARestoreObjectsFilter, audioModificationCurrentIDs, 0));
        f_size(&l, f, f->structSize);
    }
    stashed_archive_ref = (uintptr_t)r;
    const ARAArchivingControllerHostRef aref = H.instance.archivingControllerHostRef;
    if (!H.present[T_ARCHIVING] || !H.archiving.getArchiveSize || !H.archiving.readBytesFromArchive
        || !H.archiving.getDocumentArchiveID) { app(&l, " host=incomplete"); emit(&l); return kARAFalse; }
    const char *id = H.archiving.getDocumentArchiveID(aref, r);
    ARASize size = H.archiving.getArchiveSize(aref, r);
    app(&l, " archive_id=%s size=%zu", id ? id : "NULL", size);
    emit(&l);

    char header[HEADER_ROOM + 1];
    memset(header, 0, sizeof header);
    ARASize first = size < HEADER_ROOM ? size : HEADER_ROOM;
    if (!first || H.archiving.readBytesFromArchive(aref, r, 0, first, (ARAByte *)header) != kARATrue) {
        just("restore header=unreadable"); return kARAFalse;
    }
    size_t body = 0;
    if (sscanf(header, "TARA1 %zu", &body) != 1 || body >= SCRIPT_MAX || HEADER_ROOM + body > size) {
        Line t = begin("restore"); app(&t, " decode=failed body=%zu size=%zu", body, size); emit(&t);
        return kARAFalse;
    }
    char text[SCRIPT_MAX];
    if (body && H.archiving.readBytesFromArchive(aref, r, HEADER_ROOM, body, (ARAByte *)text) != kARATrue) {
        just("restore body=unreadable"); return kARAFalse;
    }
    if (H.archiving.notifyDocumentUnarchivingProgress) H.archiving.notifyDocumentUnarchivingProgress(aref, 0.5f);
    if (has_line(text, body, "stash")) { Line t = begin("restore"); app(&t, " stash=yes"); emit(&t); }
    apply_script(text, body);
    if (script_len + body < SCRIPT_MAX) { memcpy(script + script_len, text, body); script_len += body; }
    if (overread_length > 0) {
        char buf[64];
        ARASize n = (ARASize)overread_length < sizeof buf ? (ARASize)overread_length : sizeof buf;
        ARABool got = H.archiving.readBytesFromArchive(aref, r, size, n, (ARAByte *)buf);
        Line t = begin("restore"); app(&t, " overread=%d", (int)got); emit(&t);
        overread_length = 0;
    }
    if (H.archiving.notifyDocumentUnarchivingProgress) H.archiving.notifyDocumentUnarchivingProgress(aref, 1.0f);
    return kARATrue;
}

static ARABool ARA_CALL dc_storeObjectsToArchive(ARADocumentControllerRef c, ARAArchiveWriterHostRef w,
                                                 const ARAStoreObjectsFilter *f)
{
    (void)c;
    Line l = begin("storeObjectsToArchive");
    if (!f) app(&l, " filter=none");
    else {
        app(&l, " filter=yes");
        f_i(&l, "doc", HAS(f, ARAStoreObjectsFilter, documentData), GET(f, ARAStoreObjectsFilter, documentData, 0) != 0);
        app_filter_ref_list(&l, "sources", HAS(f, ARAStoreObjectsFilter, audioSourceRefs),
                            GET(f, ARAStoreObjectsFilter, audioSourceRefsCount, 0),
                            (const void *const *)GET(f, ARAStoreObjectsFilter, audioSourceRefs, 0));
        app_filter_ref_list(&l, "modifications", HAS(f, ARAStoreObjectsFilter, audioModificationRefs),
                            GET(f, ARAStoreObjectsFilter, audioModificationRefsCount, 0),
                            (const void *const *)GET(f, ARAStoreObjectsFilter, audioModificationRefs, 0));
        f_size(&l, f, f->structSize);
    }
    emit(&l);
    stashed_archive_ref = (uintptr_t)w;
    const ARAArchivingControllerHostRef aref = H.instance.archivingControllerHostRef;
    if (!H.present[T_ARCHIVING] || !H.archiving.writeBytesToArchive) return kARAFalse;
    if (H.archiving.notifyDocumentArchivingProgress) H.archiving.notifyDocumentArchivingProgress(aref, 0.5f);
    if (script_len && H.archiving.writeBytesToArchive(aref, w, HEADER_ROOM, script_len, (const ARAByte *)script) != kARATrue)
        return kARAFalse;
    char header[HEADER_ROOM];
    int n = snprintf(header, sizeof header, "TARA1 %zu\n", script_len);
    if (H.archiving.writeBytesToArchive(aref, w, 0, (ARASize)n, (const ARAByte *)header) != kARATrue) return kARAFalse;
    if (H.archiving.notifyDocumentArchivingProgress) H.archiving.notifyDocumentArchivingProgress(aref, 1.0f);
    return kARATrue;
}

/* ---- content the plug-in offers: scripted rows, events computed from their index ---- */
static void log_content(const char *name, const void *ref, int type)
{
    Line l = begin(name); f_r(&l, "ref", 1, ref); f_i(&l, "type", 1, type); emit(&l);
}
static ARABool content_available(const char *name, const void *ref, int type)
{
    log_content(name, ref, type);
    ContentRow *r = row_for(ref, type);
    return r && r->available ? kARATrue : kARAFalse;
}
static ARAContentGrade content_grade(const char *name, const void *ref, int type)
{
    log_content(name, ref, type);
    ContentRow *r = row_for(ref, type);
    return r ? r->grade : 0;
}
#define MAX_CONTENT_READERS 16
static ARAContentReaderRef content_reader(const char *name, const void *ref, int type, const ARAContentTimeRange *range)
{
    Line l = begin(name); f_r(&l, "ref", 1, ref); f_i(&l, "type", 1, type); f_range(&l, range); emit(&l);
    ContentRow *r = row_for(ref, type);
    for (int i = 0; i < MAX_CONTENT_READERS; ++i)
        if (!content_readers[i].live) {
            content_readers[i].live = 1; content_readers[i].type = type;
            content_readers[i].events = r ? r->events : 0; content_readers[i].bad = r ? r->bad : -1;
            return (ARAContentReaderRef)(uintptr_t)(0x7000 + i + 1);
        }
    return 0;
}

static ARABool ARA_CALL dc_isAudioSourceContentAvailable(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t)
{ (void)c; return content_available("isAudioSourceContentAvailable", s, t); }
static ARABool ARA_CALL dc_isAudioSourceContentAnalysisIncomplete(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t)
{
    (void)c; log_content("isAudioSourceContentAnalysisIncomplete", s, t);
    ContentRow *r = row_for(s, t);
    return r && r->incomplete ? kARATrue : kARAFalse;
}
static void ARA_CALL dc_requestAudioSourceContentAnalysis(ARADocumentControllerRef c, ARAAudioSourceRef s, ARASize n, const ARAContentType t[])
{
    (void)c;
    Line l = begin("requestAudioSourceContentAnalysis"); f_r(&l, "ref", 1, s);
    app(&l, " types=");
    for (ARASize i = 0; i < n; ++i) app(&l, "%s%d", i ? "," : "", (int)t[i]);
    emit(&l);
}
static ARAContentGrade ARA_CALL dc_getAudioSourceContentGrade(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t)
{ (void)c; return content_grade("getAudioSourceContentGrade", s, t); }
static ARAContentReaderRef ARA_CALL dc_createAudioSourceContentReader(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t, const ARAContentTimeRange *r)
{ (void)c; return content_reader("createAudioSourceContentReader", s, t, r); }
static ARABool ARA_CALL dc_isAudioModificationContentAvailable(ARADocumentControllerRef c, ARAAudioModificationRef m, ARAContentType t)
{ (void)c; return content_available("isAudioModificationContentAvailable", m, t); }
static ARAContentGrade ARA_CALL dc_getAudioModificationContentGrade(ARADocumentControllerRef c, ARAAudioModificationRef m, ARAContentType t)
{ (void)c; return content_grade("getAudioModificationContentGrade", m, t); }
static ARAContentReaderRef ARA_CALL dc_createAudioModificationContentReader(ARADocumentControllerRef c, ARAAudioModificationRef m, ARAContentType t, const ARAContentTimeRange *r)
{ (void)c; return content_reader("createAudioModificationContentReader", m, t, r); }
static ARABool ARA_CALL dc_isPlaybackRegionContentAvailable(ARADocumentControllerRef c, ARAPlaybackRegionRef p, ARAContentType t)
{ (void)c; return content_available("isPlaybackRegionContentAvailable", p, t); }
static ARAContentGrade ARA_CALL dc_getPlaybackRegionContentGrade(ARADocumentControllerRef c, ARAPlaybackRegionRef p, ARAContentType t)
{ (void)c; return content_grade("getPlaybackRegionContentGrade", p, t); }
static ARAContentReaderRef ARA_CALL dc_createPlaybackRegionContentReader(ARADocumentControllerRef c, ARAPlaybackRegionRef p, ARAContentType t, const ARAContentTimeRange *r)
{ (void)c; return content_reader("createPlaybackRegionContentReader", p, t, r); }

static int reader_index(const void *ref)
{
    int i = (int)((uintptr_t)ref - 0x7000) - 1;
    return i >= 0 && i < MAX_CONTENT_READERS && content_readers[i].live ? i : -1;
}
static ARAInt32 ARA_CALL dc_getContentReaderEventCount(ARADocumentControllerRef c, ARAContentReaderRef r)
{
    (void)c;
    Line l = begin("getContentReaderEventCount"); f_r(&l, "reader", 1, r); emit(&l);
    int i = reader_index(r);
    return i < 0 ? 0 : (ARAInt32)content_readers[i].events;
}
/* One event at a time in one buffer, overwritten by the next call, as the header allows. Every value is a
   function of the index, so a test computes what to expect. */
static union {
    ARAContentNote note; ARAContentTempoEntry tempo; ARAContentBarSignature bar; ARAContentTuning tuning;
    ARAContentKeySignature key; ARAContentChord chord;
} ev;
static const void *ARA_CALL dc_getContentReaderDataForEvent(ARADocumentControllerRef c, ARAContentReaderRef r, ARAInt32 index)
{
    (void)c;
    Line l = begin("getContentReaderDataForEvent"); f_r(&l, "reader", 1, r); f_i(&l, "index", 1, index); emit(&l);
    int i = reader_index(r);
    if (i < 0 || index == content_readers[i].bad) return 0;
    memset(&ev, 0, sizeof ev);
    static const int major[12] = { 1, 0, 1, 0, 1, 1, 0, 1, 0, 1, 0, 1 };
    switch (content_readers[i].type) {
    case kARAContentTypeNotes:
        ev.note.frequency = (index % 2) ? kARAInvalidFrequency : 440.0f + (float)index;
        ev.note.pitchNumber = (index % 3 == 2) ? kARAInvalidPitchNumber : 60 + index;
        ev.note.volume = 0.5f;
        ev.note.startPosition = 0.5 * index; ev.note.attackDuration = 0.01;
        ev.note.noteDuration = 0.25; ev.note.signalDuration = 0.3;
        break;
    case kARAContentTypeTempoEntries:
        ev.tempo.timePosition = 0.5 * index; ev.tempo.quarterPosition = (double)index;
        break;
    case kARAContentTypeBarSignatures:
        ev.bar.numerator = 3 + index; ev.bar.denominator = 4; ev.bar.position = 4.0 * index;
        break;
    case kARAContentTypeStaticTuning:
        ev.tuning.concertPitchFrequency = 432.0f; ev.tuning.root = index;
        for (int k = 0; k < 12; ++k) ev.tuning.tunings[k] = (float)(10 * k + index);
        ev.tuning.name = "Just";
        break;
    case kARAContentTypeKeySignatures:
        ev.key.root = index - 1;
        for (int k = 0; k < 12; ++k) ev.key.intervals[k] = major[k] ? kARAKeySignatureIntervalUsed : kARAKeySignatureIntervalUnused;
        ev.key.name = "Major"; ev.key.position = 4.0 * index;
        break;
    case kARAContentTypeSheetChords:
        ev.chord.root = index; ev.chord.bass = -1;
        ev.chord.intervals[0] = kARAChordDiatonicDegree1; ev.chord.intervals[1] = kARAChordDiatonicDegree3;
        ev.chord.intervals[2] = kARAChordDiatonicDegree5; ev.chord.intervals[3] = kARAChordDiatonicDegree13;
        ev.chord.intervals[4] = kARAChordIntervalUsed;
        ev.chord.name = "C\xE2\x96\xB3"; ev.chord.position = 2.0 * index;
        break;
    }
    return &ev;
}
static void ARA_CALL dc_destroyContentReader(ARADocumentControllerRef c, ARAContentReaderRef r)
{
    (void)c;
    Line l = begin("destroyContentReader"); f_r(&l, "reader", 1, r); emit(&l);
    int i = reader_index(r);
    if (i >= 0) content_readers[i].live = 0;
}
static ARAInt32 ARA_CALL dc_getProcessingAlgorithmsCount(ARADocumentControllerRef c)
{ (void)c; just("getProcessingAlgorithmsCount"); return cfg.alg_count; }
static ARAProcessingAlgorithmProperties alg_props[MAX_ALGORITHMS];
static const ARAProcessingAlgorithmProperties *ARA_CALL dc_getProcessingAlgorithmProperties(ARADocumentControllerRef c, ARAInt32 i)
{
    (void)c;
    Line l = begin("getProcessingAlgorithmProperties"); f_i(&l, "index", 1, i); emit(&l);
    if (i < 0 || i >= MAX_ALGORITHMS || cfg.alg[i].mode == 1) return 0;
    ARAProcessingAlgorithmProperties *p = &alg_props[i];
    memset(p, 0, sizeof *p);
    p->structSize = cfg.alg[i].mode == 2 ? sizeof(ARASize) : sizeof *p;
    p->persistentID = cfg.alg[i].id;
    p->name = cfg.alg[i].mode == 3 ? 0 : cfg.alg[i].name;
    return p;
}
static ARAInt32 ARA_CALL dc_getProcessingAlgorithmForAudioSource(ARADocumentControllerRef c, ARAAudioSourceRef s)
{
    (void)c;
    Line l = begin("getProcessingAlgorithmForAudioSource"); f_r(&l, "ref", 1, s); emit(&l);
    unsigned serial = (unsigned)((uintptr_t)s & 0xFFFF);
    return serial < MAX_REFS ? cfg.alg_of[serial] : 0;
}
static void ARA_CALL dc_requestProcessingAlgorithmForAudioSource(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAInt32 i)
{
    (void)c;
    Line l = begin("requestProcessingAlgorithmForAudioSource"); f_r(&l, "ref", 1, s); f_i(&l, "index", 1, i);
    f_i(&l, "editing", 1, in_edit); emit(&l);
    unsigned serial = (unsigned)((uintptr_t)s & 0xFFFF);
    if (serial < MAX_REFS) cfg.alg_of[serial] = i;
}
static ARABool ARA_CALL dc_isLicensedForCapabilities(ARADocumentControllerRef c, ARABool modal, ARASize n, const ARAContentType t[], ARAPlaybackTransformationFlags f)
{
    (void)c;
    Line l = begin("isLicensedForCapabilities");
    f_i(&l, "modal", 1, modal != 0); f_i(&l, "count", 1, (long long)n); f_i(&l, "null", 1, t == 0);
    app(&l, " types=");
    for (ARASize i = 0; i < n; ++i) app(&l, "%s%d", i ? "," : "", (int)t[i]);
    if (!n) app(&l, "-");
    f_i(&l, "flags", 1, (long long)f);
    emit(&l);
    return cfg.licensed ? kARATrue : kARAFalse;
}

static ARABool ARA_CALL dc_storeAudioSourceToAudioFileChunk(ARADocumentControllerRef c, ARAArchiveWriterHostRef w, ARAAudioSourceRef s, ARAPersistentID *id, ARABool *open)
{
    (void)c;
    static const char first_compatible[] = "org.example.ara-test.archive.v1";
    Line l = begin("storeAudioSourceToAudioFileChunk");
    f_r(&l, "ref", 1, s);
    f_i(&l, "id_out", 1, id != 0); f_i(&l, "open_out", 1, open != 0);
    emit(&l);
    stashed_archive_ref = (uintptr_t)w;
    if (cfg.chunk_fail) return kARAFalse;
    const ARAArchivingControllerHostRef aref = H.instance.archivingControllerHostRef;
    if (!H.present[T_ARCHIVING] || !H.archiving.writeBytesToArchive) return kARAFalse;
    /* The same archive as `store`: the kept script, so a restore of the chunk decodes. */
    if (script_len && H.archiving.writeBytesToArchive(aref, w, HEADER_ROOM, script_len, (const ARAByte *)script) != kARATrue)
        return kARAFalse;
    char header[HEADER_ROOM];
    int n = snprintf(header, sizeof header, "TARA1 %zu\n", script_len);
    if (H.archiving.writeBytesToArchive(aref, w, 0, (ARASize)n, (const ARAByte *)header) != kARATrue) return kARAFalse;
    if (id) *id = cfg.chunk_id[0] ? cfg.chunk_id : first_compatible;
    if (open) *open = cfg.chunk_open ? kARATrue : kARAFalse;
    return kARATrue;
}
static ARABool ARA_CALL dc_isAudioModificationPreservingAudioSourceSignal(ARADocumentControllerRef c, ARAAudioModificationRef m)
{
    (void)c;
    Line l = begin("isAudioModificationPreservingAudioSourceSignal"); f_r(&l, "ref", 1, m); emit(&l);
    unsigned serial = (unsigned)((uintptr_t)m & 0xFFFF);
    return serial < MAX_REFS && cfg.preserving[serial] ? kARATrue : kARAFalse;
}

/* Every slot of the interface, once, for the fill and for `ara_test_set_missing`. */
#define DC_SLOTS(X) \
    X(destroyDocumentController) X(getFactory) X(beginEditing) X(endEditing) X(notifyModelUpdates) \
    X(beginRestoringDocumentFromArchive) X(endRestoringDocumentFromArchive) X(storeDocumentToArchive) \
    X(updateDocumentProperties) X(createMusicalContext) X(updateMusicalContextProperties) \
    X(updateMusicalContextContent) X(destroyMusicalContext) X(createAudioSource) \
    X(updateAudioSourceProperties) X(updateAudioSourceContent) X(enableAudioSourceSamplesAccess) \
    X(deactivateAudioSourceForUndoHistory) X(destroyAudioSource) X(createAudioModification) \
    X(cloneAudioModification) X(updateAudioModificationProperties) \
    X(deactivateAudioModificationForUndoHistory) X(destroyAudioModification) X(createPlaybackRegion) \
    X(updatePlaybackRegionProperties) X(destroyPlaybackRegion) X(isAudioSourceContentAvailable) \
    X(isAudioSourceContentAnalysisIncomplete) X(requestAudioSourceContentAnalysis) \
    X(getAudioSourceContentGrade) X(createAudioSourceContentReader) \
    X(isAudioModificationContentAvailable) X(getAudioModificationContentGrade) \
    X(createAudioModificationContentReader) X(isPlaybackRegionContentAvailable) \
    X(getPlaybackRegionContentGrade) X(createPlaybackRegionContentReader) \
    X(getContentReaderEventCount) X(getContentReaderDataForEvent) X(destroyContentReader) \
    X(createRegionSequence) X(updateRegionSequenceProperties) X(destroyRegionSequence) \
    X(getPlaybackRegionHeadAndTailTime) X(restoreObjectsFromArchive) X(storeObjectsToArchive) \
    X(getProcessingAlgorithmsCount) X(getProcessingAlgorithmProperties) \
    X(getProcessingAlgorithmForAudioSource) X(requestProcessingAlgorithmForAudioSource) \
    X(isLicensedForCapabilities) X(storeAudioSourceToAudioFileChunk) \
    X(isAudioModificationPreservingAudioSourceSignal)

typedef struct { const char *name; size_t offset; } SlotRow;
#define ROW(n) { #n, offsetof(ARADocumentControllerInterface, n) },
static const SlotRow slot_rows[] = { DC_SLOTS(ROW) };
#undef ROW

static ARADocumentControllerInterface dc;
static ARADocumentControllerInstance controller;

static void build_dc(void)
{
    memset(&dc, 0, sizeof dc);
#define PUT(n) dc.n = dc_##n;
    DC_SLOTS(PUT)
#undef PUT
    dc.structSize = cfg.dc_size ? cfg.dc_size : sizeof dc;
    for (size_t m = 0; m < cfg.missing_count; ++m)
        for (size_t i = 0; i < sizeof slot_rows / sizeof slot_rows[0]; ++i)
            if (!strcmp(slot_rows[i].name, cfg.missing[m]))
                memset((char *)&dc + slot_rows[i].offset, 0, sizeof(void (*)(void)));
    controller.structSize = sizeof controller;
    controller.documentControllerRef = (ARADocumentControllerRef)(void *)(uintptr_t)0xD0C;
    controller.documentControllerInterface = &dc;
}

/* ---- the plug-in extension: what a companion shell's bind answers ----

   Each bind makes an instance with serial s from 1. Its refs are `0xA0000 | s << 4 | role` (0 extension,
   1 playback renderer, 2 editor renderer, 3 editor view). An interface exists when the host did not name the
   role known or assigned it (the header's rule), unless `bind_mode` bends that. Every interface call logs
   `<role>.<call> instance=<s> ...`. */
#define MAX_INSTANCES 16
static ARAPlugInExtensionInstance insts[MAX_INSTANCES];
static ARAPlaybackRendererInterface pb_if;
static ARAEditorRendererInterface er_if;
static ARAEditorViewInterface ev_if;

static unsigned inst_of(const void *ref) { return (unsigned)(((uintptr_t)ref >> 4) & 0xFFF); }
static void *inst_ref(unsigned s, unsigned role) { return (void *)(uintptr_t)(0xA0000u | (s << 4) | role); }

static void ARA_CALL pb_add(ARAPlaybackRendererRef r, ARAPlaybackRegionRef p)
{ Line l = begin("playbackRenderer.addPlaybackRegion"); app(&l, " instance=%u", inst_of(r)); f_r(&l, "region", 1, p); emit(&l); }
static void ARA_CALL pb_remove(ARAPlaybackRendererRef r, ARAPlaybackRegionRef p)
{ Line l = begin("playbackRenderer.removePlaybackRegion"); app(&l, " instance=%u", inst_of(r)); f_r(&l, "region", 1, p); emit(&l); }
static void ARA_CALL er_add(ARAEditorRendererRef r, ARAPlaybackRegionRef p)
{ Line l = begin("editorRenderer.addPlaybackRegion"); app(&l, " instance=%u", inst_of(r)); f_r(&l, "region", 1, p); emit(&l); }
static void ARA_CALL er_remove(ARAEditorRendererRef r, ARAPlaybackRegionRef p)
{ Line l = begin("editorRenderer.removePlaybackRegion"); app(&l, " instance=%u", inst_of(r)); f_r(&l, "region", 1, p); emit(&l); }
static void ARA_CALL er_add_seq(ARAEditorRendererRef r, ARARegionSequenceRef p)
{ Line l = begin("editorRenderer.addRegionSequence"); app(&l, " instance=%u", inst_of(r)); f_r(&l, "sequence", 1, p); emit(&l); }
static void ARA_CALL er_remove_seq(ARAEditorRendererRef r, ARARegionSequenceRef p)
{ Line l = begin("editorRenderer.removeRegionSequence"); app(&l, " instance=%u", inst_of(r)); f_r(&l, "sequence", 1, p); emit(&l); }
static void ARA_CALL ev_select(ARAEditorViewRef r, const ARAViewSelection *sel)
{
    Line l = begin("editorView.notifySelection");
    app(&l, " instance=%u", inst_of(r));
    app(&l, " struct_size=%zu", sel ? (size_t)sel->structSize : (size_t)0);
    if (sel) {
        app(&l, " regions=[");
        for (ARASize i = 0; i < sel->playbackRegionRefsCount; ++i) app(&l, i ? ",0x%zx" : "0x%zx", (size_t)(uintptr_t)sel->playbackRegionRefs[i]);
        app(&l, "] sequences=[");
        for (ARASize i = 0; i < sel->regionSequenceRefsCount; ++i) app(&l, i ? ",0x%zx" : "0x%zx", (size_t)(uintptr_t)sel->regionSequenceRefs[i]);
        app(&l, "]");
        f_range(&l, sel->timeRange);
        /* The header: a count of 0 goes with a NULL pointer. */
        app(&l, " regions_null=%d sequences_null=%d", sel->playbackRegionRefs == 0, sel->regionSequenceRefs == 0);
    }
    emit(&l);
}
static void ARA_CALL ev_hide(ARAEditorViewRef r, ARASize n, const ARARegionSequenceRef refs[])
{
    Line l = begin("editorView.notifyHideRegionSequences");
    app(&l, " instance=%u sequences=[", inst_of(r));
    for (ARASize i = 0; i < n; ++i) app(&l, i ? ",0x%zx" : "0x%zx", (size_t)(uintptr_t)refs[i]);
    app(&l, "] null=%d", refs == 0);
    emit(&l);
}

const ARAPlugInExtensionInstance *ara_test_bind(ARADocumentControllerRef c, ARAPlugInInstanceRoleFlags known,
                                                ARAPlugInInstanceRoleFlags assigned)
{
    ensure();
    Line l = begin("bind");
    f_r(&l, "controller", 1, c);
    app(&l, " known=%d assigned=%d", (int)known, (int)assigned);
    emit(&l);
    if (cfg.bind_mode == 1 || inst_count >= MAX_INSTANCES) return 0;
    pb_if.structSize = sizeof pb_if; pb_if.addPlaybackRegion = pb_add; pb_if.removePlaybackRegion = pb_remove;
    er_if.structSize = sizeof er_if; er_if.addPlaybackRegion = er_add; er_if.removePlaybackRegion = er_remove;
    er_if.addRegionSequence = er_add_seq; er_if.removeRegionSequence = er_remove_seq;
    ev_if.structSize = sizeof ev_if; ev_if.notifySelection = ev_select; ev_if.notifyHideRegionSequences = ev_hide;
    unsigned s = ++inst_count;
    ARAPlugInExtensionInstance *i = &insts[s - 1];
    memset(i, 0, sizeof *i);
    i->structSize = cfg.bind_mode == 4 ? 8
                    : cfg.bind_mode == 5 ? offsetof(ARAPlugInExtensionInstance, plugInExtensionInterface) + sizeof i->plugInExtensionInterface
                    : sizeof *i;
    i->plugInExtensionRef = inst_ref(s, 0);
#define ENABLED(role) (!(known & (role)) || (assigned & (role)))
    if (ENABLED(kARAPlaybackRendererRole) && cfg.bind_mode != 3) {
        i->playbackRendererRef = inst_ref(s, 1); i->playbackRendererInterface = &pb_if;
    }
    if (ENABLED(kARAEditorRendererRole) || (cfg.bind_mode == 2 && (known & kARAEditorRendererRole))) {
        i->editorRendererRef = inst_ref(s, 2); i->editorRendererInterface = &er_if;
    }
    if (ENABLED(kARAEditorViewRole)) {
        i->editorViewRef = inst_ref(s, 3); i->editorViewInterface = &ev_if;
    }
#undef ENABLED
    return i;
}
void ara_test_set_bind_mode(int mode) { ensure(); cfg.bind_mode = mode; }
unsigned ara_test_instance_count(void) { ensure(); return inst_count; }
void ara_test_note(const char *text)
{
    ensure();
    Line l = begin("note");
    app(&l, " %s", text ? text : "");
    emit(&l);
}
void ara_test_set_head_tail(double head, double tail) { ensure(); cfg.head = head; cfg.tail = tail; }
long ara_test_head_tail_calls(void) { ensure(); return head_tail_calls; }
void ara_test_head_tail_hold(int hold) { ensure(); STORE(&head_tail_hold, hold ? 1 : 0); }
long ara_test_head_tail_inside(void) { ensure(); return LOAD(&head_tail_inside); }

/* ---- the factory ---- */
static void ARA_CALL f_initialize(const ARAInterfaceConfiguration *config)
{
    ensure();
    ++init_count;
    int has_gen = HAS(config, ARAInterfaceConfiguration, desiredApiGeneration);
    int has_cell = HAS(config, ARAInterfaceConfiguration, assertFunctionAddress);
    Line l = begin("initialize");
    f_i(&l, "gen", has_gen, GET(config, ARAInterfaceConfiguration, desiredApiGeneration, 0));
    f_size(&l, config, config ? config->structSize : 0);
    emit(&l);
    seen_config_size = config ? config->structSize : 0;
    seen_generation = GET(config, ARAInterfaceConfiguration, desiredApiGeneration, 0);
    assert_cell = has_cell ? config->assertFunctionAddress : 0;
}
static void ARA_CALL f_uninitialize(void)
{
    ensure();
    ++uninit_count;
    just("uninitialize");
}

/* Copies a host struct cut at the `structSize` it carries, zero beyond. */
static void snapshot(void *dst, size_t dst_size, const void *src, ARASize src_size)
{
    memset(dst, 0, dst_size);
    memcpy(dst, src, src_size < dst_size ? src_size : dst_size);
}
#define SNAP_TABLE(idx, field, ptr) do { \
        const void *t_ = (ptr); \
        if (t_) { \
            ARASize sz_; memcpy(&sz_, t_, sizeof sz_); \
            snapshot(&H.field, sizeof H.field, t_, sz_); \
            H.size[idx] = sz_; H.present[idx] = 1; \
        } } while (0)

static const ARADocumentControllerInstance *ARA_CALL f_createDocumentController(
    const ARADocumentControllerHostInstance *host, const ARADocumentProperties *properties)
{
    ensure();
    Line l = begin("createDocumentController");
    f_s(&l, "name", HAS(properties, ARADocumentProperties, name), GET(properties, ARADocumentProperties, name, 0));
    if (host) app(&l, " host_struct_size=%zu", (size_t)host->structSize); else app(&l, " host_struct_size=n/a");
    if (properties) app(&l, " props_struct_size=%zu", (size_t)properties->structSize); else app(&l, " props_struct_size=n/a");
    emit(&l);

    memset(&H, 0, sizeof H);
    if (host) {
        snapshot(&H.instance, sizeof H.instance, host, host->structSize);
        H.size[T_INSTANCE] = host->structSize;
        H.present[T_INSTANCE] = 1;
        SNAP_TABLE(T_AUDIO, audio, H.instance.audioAccessControllerInterface);
        SNAP_TABLE(T_ARCHIVING, archiving, H.instance.archivingControllerInterface);
        SNAP_TABLE(T_CONTENT, content, H.instance.contentAccessControllerInterface);
        SNAP_TABLE(T_MODEL_UPDATE, model_update, H.instance.modelUpdateControllerInterface);
        SNAP_TABLE(T_PLAYBACK, playback, H.instance.playbackControllerInterface);
    }
    build_dc();
    if (cfg.create_mode[K_CONTROLLER] == 1) return 0;
    if (cfg.create_mode[K_CONTROLLER] == 2)
        controller.documentControllerRef = (ARADocumentControllerRef)(void *)(intptr_t)-1;
    return &controller;
}

static ARAFactory factory;
static const ARAPersistentID compatible_archives[] = { "org.example.ara-test.archive.v1", "org.example.ara-test.archive.v0" };
static const ARAContentType analyzeable[] = { kARAContentTypeNotes, kARAContentTypeTempoEntries };

static const ARAFactory *the_factory(void)
{
    ensure();
    memset(&factory, 0, sizeof factory);
    factory.structSize = cfg.factory_size ? cfg.factory_size : sizeof factory;
    factory.lowestSupportedApiGeneration = cfg.low;
    factory.highestSupportedApiGeneration = cfg.high;
    factory.factoryID = "org.example.ara-test.factory.v1";
    factory.initializeARAWithConfiguration = f_initialize;
    factory.uninitializeARA = f_uninitialize;
    factory.plugInName = "Test Plug-In";
    factory.manufacturerName = "Example Maker";
    factory.informationURL = "https://example.invalid/";
    factory.version = "1.2.3";
    factory.createDocumentControllerWithDocument = f_createDocumentController;
    factory.documentArchiveID = "org.example.ara-test.archive.v2";
    factory.compatibleDocumentArchiveIDsCount = 2;
    factory.compatibleDocumentArchiveIDs = compatible_archives;
    factory.analyzeableContentTypesCount = 2;
    factory.analyzeableContentTypes = analyzeable;
    factory.supportedPlaybackTransformationFlags = cfg.flags;
    factory.supportsStoringAudioFileChunks = cfg.chunks_off ? kARAFalse : kARATrue;
    return &factory;
}

/* ---- exported: configuration ---- */
void ara_test_reset(void) { reset_state(); }
const ARAFactory *ara_test_factory(void) { return the_factory(); }
void ara_test_set_generation_range(ARAAPIGeneration low, ARAAPIGeneration high) { ensure(); cfg.low = low; cfg.high = high; }
void ara_test_set_transformation_flags(ARAPlaybackTransformationFlags flags) { ensure(); cfg.flags = flags; }
void ara_test_set_factory_struct_size(ARASize size) { ensure(); cfg.factory_size = size; }
void ara_test_set_get_factory(int mode) { ensure(); cfg.get_factory_mode = mode; }
void ara_test_set_supports_chunks(int supported) { ensure(); cfg.chunks_off = !supported; }
int ara_test_held_readers(void)
{
    int n = 0;
    ensure();
    for (int i = 0; i < MAX_HELD; ++i) n += held[i].reader != 0;
    return n;
}
void ara_test_set_dc_struct_size(ARASize size) { ensure(); cfg.dc_size = size; }
void ara_test_set_create_result(const char *what, int mode)
{
    static const char *const names[K_COUNT] = { "controller", "musical_context", "region_sequence",
                                               "audio_source", "audio_modification", "playback_region" };
    ensure();
    for (int i = 0; i < K_COUNT; ++i)
        if (what && !strcmp(what, names[i])) cfg.create_mode[i] = mode;
}
void ara_test_set_missing(const char *callback)
{
    ensure();
    if (!callback || cfg.missing_count >= MAX_MISSING) return;
    strncpy(cfg.missing[cfg.missing_count], callback, sizeof cfg.missing[0] - 1);
    cfg.missing[cfg.missing_count][sizeof cfg.missing[0] - 1] = 0;
    ++cfg.missing_count;
    if (H.present[T_INSTANCE]) build_dc();
}

/* ---- exported: the log ---- */
size_t ara_test_log_len(void) { ensure(); return log_count; }
const char *ara_test_log_line(size_t i) { ensure(); return i < log_count ? log_lines[i] : 0; }
void ara_test_log_clear(void) { ensure(); log_count = 0; log_lost = 0; }
size_t ara_test_log_lost(void) { ensure(); return log_lost; }

/* ---- exported: what the plug-in saw ---- */
unsigned ara_test_init_count(void) { ensure(); return init_count; }
unsigned ara_test_uninit_count(void) { ensure(); return uninit_count; }
ARASize ara_test_seen_config_size(void) { ensure(); return seen_config_size; }
ARAAPIGeneration ara_test_seen_generation(void) { ensure(); return seen_generation; }
uintptr_t ara_test_seen_assert_cell(void) { ensure(); return (uintptr_t)assert_cell; }
uintptr_t ara_test_read_assert_cell(void)
{
    ensure();
    uintptr_t v = 0;
    if (assert_cell) { ARAAssertFunction f = *assert_cell; memcpy(&v, &f, sizeof v); }
    return v;
}
void ara_test_write_assert_cell(uintptr_t v)
{
    ensure();
    if (assert_cell) { ARAAssertFunction f; memcpy(&f, &v, sizeof f); *assert_cell = f; }
}
void ara_test_raise_assert(ARAAssertCategory category, const char *text)
{
    static const int argument = 0;
    ensure();
    if (assert_cell && *assert_cell) (*assert_cell)(category, &argument, text);
}

static int kind_index(const char *kind)
{
    static const char *const names[K_COUNT] = { 0, "musical_context", "region_sequence", "audio_source",
                                               "audio_modification", "playback_region" };
    for (int i = 1; i < K_COUNT; ++i) if (kind && !strcmp(kind, names[i])) return i;
    return -1;
}
uintptr_t ara_test_host_ref(const char *kind, unsigned serial)
{
    ensure();
    int k = kind_index(kind);
    if (k < 0 || serial == 0 || serial >= MAX_REFS || serial > serials[k]) return 0;
    return host_refs[k][serial];
}
uintptr_t ara_test_controller_host_ref(const char *which)
{
    ensure();
    if (!which) return 0;
    if (!strcmp(which, "audio")) return (uintptr_t)H.instance.audioAccessControllerHostRef;
    if (!strcmp(which, "archiving")) return (uintptr_t)H.instance.archivingControllerHostRef;
    if (!strcmp(which, "content")) return (uintptr_t)H.instance.contentAccessControllerHostRef;
    if (!strcmp(which, "model_update")) return (uintptr_t)H.instance.modelUpdateControllerHostRef;
    if (!strcmp(which, "playback")) return (uintptr_t)H.instance.playbackControllerHostRef;
    return 0;
}

/* ---- exported: host-table inspection ---- */
static const char *const table_names[T_COUNT] = { "instance", "audio", "archiving", "content", "model_update", "playback" };
static int table_index(const char *name)
{
    for (int i = 0; i < T_COUNT; ++i) if (name && !strcmp(name, table_names[i])) return i;
    return -1;
}
ARASize ara_test_host_struct_size(const char *which)
{
    ensure();
    int t = table_index(which);
    return t >= 0 && H.present[t] ? H.size[t] : 0;
}

typedef struct { int table; const char *field; size_t end; } FieldRow;
#define FLD(t, T, m) { t, #m, offsetof(T, m) + sizeof(((T *)0)->m) },
static const FieldRow field_rows[] = {
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, structSize)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, audioAccessControllerHostRef)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, audioAccessControllerInterface)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, archivingControllerHostRef)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, archivingControllerInterface)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, contentAccessControllerHostRef)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, contentAccessControllerInterface)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, modelUpdateControllerHostRef)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, modelUpdateControllerInterface)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, playbackControllerHostRef)
    FLD(T_INSTANCE, ARADocumentControllerHostInstance, playbackControllerInterface)
    FLD(T_AUDIO, ARAAudioAccessControllerInterface, structSize)
    FLD(T_AUDIO, ARAAudioAccessControllerInterface, createAudioReaderForSource)
    FLD(T_AUDIO, ARAAudioAccessControllerInterface, readAudioSamples)
    FLD(T_AUDIO, ARAAudioAccessControllerInterface, destroyAudioReader)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, structSize)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, getArchiveSize)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, readBytesFromArchive)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, writeBytesToArchive)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, notifyDocumentArchivingProgress)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, notifyDocumentUnarchivingProgress)
    FLD(T_ARCHIVING, ARAArchivingControllerInterface, getDocumentArchiveID)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, structSize)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, isMusicalContextContentAvailable)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, getMusicalContextContentGrade)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, createMusicalContextContentReader)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, isAudioSourceContentAvailable)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, getAudioSourceContentGrade)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, createAudioSourceContentReader)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, getContentReaderEventCount)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, getContentReaderDataForEvent)
    FLD(T_CONTENT, ARAContentAccessControllerInterface, destroyContentReader)
    FLD(T_MODEL_UPDATE, ARAModelUpdateControllerInterface, structSize)
    FLD(T_MODEL_UPDATE, ARAModelUpdateControllerInterface, notifyAudioSourceAnalysisProgress)
    FLD(T_MODEL_UPDATE, ARAModelUpdateControllerInterface, notifyAudioSourceContentChanged)
    FLD(T_MODEL_UPDATE, ARAModelUpdateControllerInterface, notifyAudioModificationContentChanged)
    FLD(T_MODEL_UPDATE, ARAModelUpdateControllerInterface, notifyPlaybackRegionContentChanged)
    FLD(T_MODEL_UPDATE, ARAModelUpdateControllerInterface, notifyDocumentDataChanged)
    FLD(T_PLAYBACK, ARAPlaybackControllerInterface, structSize)
    FLD(T_PLAYBACK, ARAPlaybackControllerInterface, requestStartPlayback)
    FLD(T_PLAYBACK, ARAPlaybackControllerInterface, requestStopPlayback)
    FLD(T_PLAYBACK, ARAPlaybackControllerInterface, requestSetPlaybackPosition)
    FLD(T_PLAYBACK, ARAPlaybackControllerInterface, requestSetCycleRange)
    FLD(T_PLAYBACK, ARAPlaybackControllerInterface, requestEnableCycle)
};
#undef FLD

int ara_test_host_implements(const char *table, const char *field)
{
    ensure();
    int t = table_index(table);
    if (t < 0 || !field) return -1;
    for (size_t i = 0; i < sizeof field_rows / sizeof field_rows[0]; ++i)
        if (field_rows[i].table == t && !strcmp(field_rows[i].field, field))
            return H.present[t] && field_rows[i].end <= H.size[t];
    return -1;
}

/* ---- exported: calls into the host ---- */
uintptr_t ara_test_audio_create_reader(uintptr_t cref, uintptr_t source_host_ref, int use64)
{
    ensure();
    if (!H.present[T_AUDIO] || !H.audio.createAudioReaderForSource) return 0;
    return (uintptr_t)H.audio.createAudioReaderForSource(
        (ARAAudioAccessControllerHostRef)pick(cref, (void *)H.instance.audioAccessControllerHostRef),
        (ARAAudioSourceHostRef)source_host_ref, use64 ? kARATrue : kARAFalse);
}
int ara_test_audio_read(uintptr_t cref, uintptr_t reader, int64_t position, int64_t count, unsigned channels,
                        int use64, void *out)
{
    void *buffers[64];
    ensure();
    if (!H.present[T_AUDIO] || !H.audio.readAudioSamples) return -99;
    if (channels > 64) return -98;
    size_t element = use64 ? 8 : 4;
    for (unsigned c = 0; c < channels; ++c) buffers[c] = (char *)out + (size_t)c * (size_t)count * element;
    return (int)H.audio.readAudioSamples(
        (ARAAudioAccessControllerHostRef)pick(cref, (void *)H.instance.audioAccessControllerHostRef),
        (ARAAudioReaderHostRef)reader, position, count, buffers);
}
void ara_test_audio_destroy_reader(uintptr_t cref, uintptr_t reader)
{
    ensure();
    if (!H.present[T_AUDIO] || !H.audio.destroyAudioReader) return;
    H.audio.destroyAudioReader(
        (ARAAudioAccessControllerHostRef)pick(cref, (void *)H.instance.audioAccessControllerHostRef),
        (ARAAudioReaderHostRef)reader);
}

static ARAArchivingControllerHostRef archive_ref(uintptr_t cref)
{
    return (ARAArchivingControllerHostRef)pick(cref, (void *)H.instance.archivingControllerHostRef);
}
ARASize ara_test_archive_size(uintptr_t cref, uintptr_t reader)
{
    ensure();
    if (!H.present[T_ARCHIVING] || !H.archiving.getArchiveSize) return 0;
    return H.archiving.getArchiveSize(archive_ref(cref), (ARAArchiveReaderHostRef)reader);
}
int ara_test_archive_read(uintptr_t cref, uintptr_t reader, ARASize position, ARASize length, void *buffer)
{
    ensure();
    if (!H.present[T_ARCHIVING] || !H.archiving.readBytesFromArchive) return -99;
    return (int)H.archiving.readBytesFromArchive(archive_ref(cref), (ARAArchiveReaderHostRef)reader, position,
                                                 length, (ARAByte *)buffer);
}
int ara_test_archive_write(uintptr_t cref, uintptr_t writer, ARASize position, ARASize length, const void *buffer)
{
    ensure();
    if (!H.present[T_ARCHIVING] || !H.archiving.writeBytesToArchive) return -99;
    return (int)H.archiving.writeBytesToArchive(archive_ref(cref), (ARAArchiveWriterHostRef)writer, position,
                                                length, (const ARAByte *)buffer);
}
void ara_test_archive_progress(uintptr_t cref, float value, int unarchiving)
{
    ensure();
    if (!H.present[T_ARCHIVING]) return;
    if (unarchiving) {
        if (H.archiving.notifyDocumentUnarchivingProgress)
            H.archiving.notifyDocumentUnarchivingProgress(archive_ref(cref), value);
    } else if (H.archiving.notifyDocumentArchivingProgress) {
        H.archiving.notifyDocumentArchivingProgress(archive_ref(cref), value);
    }
}
const char *ara_test_archive_document_id(uintptr_t cref, uintptr_t reader)
{
    ensure();
    if (!H.present[T_ARCHIVING] || !H.archiving.getDocumentArchiveID) return 0;
    return H.archiving.getDocumentArchiveID(archive_ref(cref), (ARAArchiveReaderHostRef)reader);
}

void ara_test_notify_analysis(uintptr_t cref, uintptr_t source, int state, float value)
{ ensure(); fire(cref, N_ANALYSIS, source, state, value, 0, 0); }
void ara_test_notify_source_content(uintptr_t cref, uintptr_t host_ref, int has_range, double start, double duration, int flags)
{ ensure(); fire(cref, N_SOURCE, host_ref, has_range, start, duration, flags); }
void ara_test_notify_modification_content(uintptr_t cref, uintptr_t host_ref, int has_range, double start, double duration, int flags)
{ ensure(); fire(cref, N_MODIFICATION, host_ref, has_range, start, duration, flags); }
void ara_test_notify_region_content(uintptr_t cref, uintptr_t host_ref, int has_range, double start, double duration, int flags)
{ ensure(); fire(cref, N_REGION, host_ref, has_range, start, duration, flags); }
void ara_test_notify_document_data(uintptr_t cref) { ensure(); fire(cref, N_DOCUMENT, 0, 0, 0, 0, 0); }

uintptr_t ara_test_held_reader(int index)
{
    ensure();
    return index >= 0 && index < MAX_HELD ? held[index].reader : 0;
}
int ara_test_host_content_available(uintptr_t cref, uintptr_t subject, int type)
{
    ensure();
    if (!H.present[T_CONTENT] || !H.content.isAudioSourceContentAvailable) return -99;
    return (int)H.content.isAudioSourceContentAvailable(
        (ARAContentAccessControllerHostRef)pick(cref, (void *)H.instance.contentAccessControllerHostRef),
        (ARAAudioSourceHostRef)subject, type);
}
uintptr_t ara_test_stashed_archive_ref(void) { ensure(); return stashed_archive_ref; }
void ara_test_playback(uintptr_t cref, int which, double a, double b)
{
    ensure();
    if (!H.present[T_PLAYBACK]) return;
    ARAPlaybackControllerHostRef ref = (ARAPlaybackControllerHostRef)pick(cref, (void *)H.instance.playbackControllerHostRef);
    const ARAPlaybackControllerInterface *p = &H.playback;
    switch (which) {
    case 0: if (p->requestStartPlayback) p->requestStartPlayback(ref); break;
    case 1: if (p->requestStopPlayback) p->requestStopPlayback(ref); break;
    case 2: if (p->requestSetPlaybackPosition) p->requestSetPlaybackPosition(ref, a); break;
    case 3: if (p->requestSetCycleRange) p->requestSetCycleRange(ref, a, b); break;
    case 4: if (p->requestEnableCycle) p->requestEnableCycle(ref, a != 0.0 ? kARATrue : kARAFalse); break;
    }
}

int ara_test_content_present(void) { ensure(); return H.present[T_CONTENT]; }
int ara_test_playback_present(void) { ensure(); return H.present[T_PLAYBACK]; }
