/* An independent ARA 2.3 plug-in in C99: the document controller side only (no companion API, no
   CLAP or VST3 shell), compiled from the real ARA headers by the platform's C compiler.

   The plug-in RECORDS what its host sent, in order, before it orders, validates or repairs anything:
   it never refuses a call and never checks a rule, it logs one line per callback and returns. It
   honours the `structSize` of every struct the host hands it: a field is read only when
   `offset + size <= structSize` (stricter than ARA_IMPLEMENTS_FIELD), otherwise the log prints `n/a`.

   It is configured only through the `ara_test_*` calls below. In a later piece an archive will
   configure it instead.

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

typedef struct {
    ARAAPIGeneration low, high;
    ARAPlaybackTransformationFlags flags;
    ARASize factory_size, dc_size;
    int create_mode[K_COUNT];
    char missing[MAX_MISSING][64];
    size_t missing_count;
    int hold_readers;
} Config;
static Config cfg;

enum { N_ANALYSIS, N_SOURCE, N_MODIFICATION, N_REGION, N_DOCUMENT };
typedef struct { int kind; uintptr_t host_ref; int arg; double a, b; int flags; } Queued;
static Queued queue[MAX_QUEUE];
static size_t queue_count;

static unsigned init_count, uninit_count;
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

static int ready;
static void reset_state(void)
{
    memset(&cfg, 0, sizeof cfg);
    cfg.low = kARAAPIGeneration_2_0_Final;
    cfg.high = kARAAPIGeneration_2_3_Final;
    cfg.flags = kARAPlaybackTransformationTimestretch | kARAPlaybackTransformationTimestretchReflectingTempo
                | kARAPlaybackTransformationContentBasedFades;
    memset(queue, 0, sizeof queue); queue_count = 0;
    init_count = uninit_count = 0;
    seen_config_size = 0; seen_generation = 0; assert_cell = 0;
    memset(serials, 0, sizeof serials);
    memset(held, 0, sizeof held);
    memset(host_refs, 0, sizeof host_refs);
    memset(&H, 0, sizeof H);
    log_count = 0; log_lost = 0;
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
                H.instance.audioAccessControllerHostRef, (ARAAudioSourceHostRef)host_refs[3][serial], kARAFalse);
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
static const ARAFactory *ARA_CALL dc_getFactory(ARADocumentControllerRef c) { (void)c; return the_factory(); }
static void ARA_CALL dc_beginEditing(ARADocumentControllerRef c) { (void)c; just("beginEditing"); }
static void ARA_CALL dc_endEditing(ARADocumentControllerRef c) { (void)c; just("endEditing"); }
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
    if (enable) hold_create(s); else hold_destroy(s);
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

static void ARA_CALL dc_getPlaybackRegionHeadAndTailTime(ARADocumentControllerRef c, ARAPlaybackRegionRef r,
                                                         ARATimeDuration *head, ARATimeDuration *tail)
{
    (void)c; (void)r;
    just("getPlaybackRegionHeadAndTailTime");
    if (head) *head = 0.0;
    if (tail) *tail = 0.0;
}

/* Slots with no behaviour of their own: log the member name, return a harmless value. */
static ARABool ARA_CALL dc_isAudioSourceContentAvailable(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t)
{ (void)c; (void)s; (void)t; just("isAudioSourceContentAvailable"); return kARAFalse; }
static ARABool ARA_CALL dc_isAudioSourceContentAnalysisIncomplete(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t)
{ (void)c; (void)s; (void)t; just("isAudioSourceContentAnalysisIncomplete"); return kARAFalse; }
static void ARA_CALL dc_requestAudioSourceContentAnalysis(ARADocumentControllerRef c, ARAAudioSourceRef s, ARASize n, const ARAContentType t[])
{ (void)c; (void)s; (void)n; (void)t; just("requestAudioSourceContentAnalysis"); }
static ARAContentGrade ARA_CALL dc_getAudioSourceContentGrade(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t)
{ (void)c; (void)s; (void)t; just("getAudioSourceContentGrade"); return 0; }
static ARAContentReaderRef ARA_CALL dc_createAudioSourceContentReader(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAContentType t, const ARAContentTimeRange *r)
{ (void)c; (void)s; (void)t; (void)r; just("createAudioSourceContentReader"); return 0; }
static ARABool ARA_CALL dc_isAudioModificationContentAvailable(ARADocumentControllerRef c, ARAAudioModificationRef m, ARAContentType t)
{ (void)c; (void)m; (void)t; just("isAudioModificationContentAvailable"); return kARAFalse; }
static ARAContentGrade ARA_CALL dc_getAudioModificationContentGrade(ARADocumentControllerRef c, ARAAudioModificationRef m, ARAContentType t)
{ (void)c; (void)m; (void)t; just("getAudioModificationContentGrade"); return 0; }
static ARAContentReaderRef ARA_CALL dc_createAudioModificationContentReader(ARADocumentControllerRef c, ARAAudioModificationRef m, ARAContentType t, const ARAContentTimeRange *r)
{ (void)c; (void)m; (void)t; (void)r; just("createAudioModificationContentReader"); return 0; }
static ARABool ARA_CALL dc_isPlaybackRegionContentAvailable(ARADocumentControllerRef c, ARAPlaybackRegionRef p, ARAContentType t)
{ (void)c; (void)p; (void)t; just("isPlaybackRegionContentAvailable"); return kARAFalse; }
static ARAContentGrade ARA_CALL dc_getPlaybackRegionContentGrade(ARADocumentControllerRef c, ARAPlaybackRegionRef p, ARAContentType t)
{ (void)c; (void)p; (void)t; just("getPlaybackRegionContentGrade"); return 0; }
static ARAContentReaderRef ARA_CALL dc_createPlaybackRegionContentReader(ARADocumentControllerRef c, ARAPlaybackRegionRef p, ARAContentType t, const ARAContentTimeRange *r)
{ (void)c; (void)p; (void)t; (void)r; just("createPlaybackRegionContentReader"); return 0; }
static ARAInt32 ARA_CALL dc_getContentReaderEventCount(ARADocumentControllerRef c, ARAContentReaderRef r)
{ (void)c; (void)r; just("getContentReaderEventCount"); return 0; }
static const void *ARA_CALL dc_getContentReaderDataForEvent(ARADocumentControllerRef c, ARAContentReaderRef r, ARAInt32 i)
{ (void)c; (void)r; (void)i; just("getContentReaderDataForEvent"); return 0; }
static void ARA_CALL dc_destroyContentReader(ARADocumentControllerRef c, ARAContentReaderRef r)
{ (void)c; (void)r; just("destroyContentReader"); }
static ARABool ARA_CALL dc_restoreObjectsFromArchive(ARADocumentControllerRef c, ARAArchiveReaderHostRef r, const ARARestoreObjectsFilter *f)
{ (void)c; (void)r; (void)f; just("restoreObjectsFromArchive"); return kARAFalse; }
static ARABool ARA_CALL dc_storeObjectsToArchive(ARADocumentControllerRef c, ARAArchiveWriterHostRef w, const ARAStoreObjectsFilter *f)
{ (void)c; (void)w; (void)f; just("storeObjectsToArchive"); return kARAFalse; }
static ARAInt32 ARA_CALL dc_getProcessingAlgorithmsCount(ARADocumentControllerRef c)
{ (void)c; just("getProcessingAlgorithmsCount"); return 0; }
static const ARAProcessingAlgorithmProperties *ARA_CALL dc_getProcessingAlgorithmProperties(ARADocumentControllerRef c, ARAInt32 i)
{ (void)c; (void)i; just("getProcessingAlgorithmProperties"); return 0; }
static ARAInt32 ARA_CALL dc_getProcessingAlgorithmForAudioSource(ARADocumentControllerRef c, ARAAudioSourceRef s)
{ (void)c; (void)s; just("getProcessingAlgorithmForAudioSource"); return 0; }
static void ARA_CALL dc_requestProcessingAlgorithmForAudioSource(ARADocumentControllerRef c, ARAAudioSourceRef s, ARAInt32 i)
{ (void)c; (void)s; (void)i; just("requestProcessingAlgorithmForAudioSource"); }
static ARABool ARA_CALL dc_isLicensedForCapabilities(ARADocumentControllerRef c, ARABool modal, ARASize n, const ARAContentType t[], ARAPlaybackTransformationFlags f)
{ (void)c; (void)modal; (void)n; (void)t; (void)f; just("isLicensedForCapabilities"); return kARAFalse; }
static ARABool ARA_CALL dc_storeAudioSourceToAudioFileChunk(ARADocumentControllerRef c, ARAArchiveWriterHostRef w, ARAAudioSourceRef s, ARAPersistentID *id, ARABool *open)
{ (void)c; (void)w; (void)s; (void)id; (void)open; just("storeAudioSourceToAudioFileChunk"); return kARAFalse; }
static ARABool ARA_CALL dc_isAudioModificationPreservingAudioSourceSignal(ARADocumentControllerRef c, ARAAudioModificationRef m)
{ (void)c; (void)m; just("isAudioModificationPreservingAudioSourceSignal"); return kARAFalse; }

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
    factory.supportsStoringAudioFileChunks = kARATrue;
    return &factory;
}

/* ---- exported: configuration ---- */
void ara_test_reset(void) { reset_state(); }
const ARAFactory *ara_test_factory(void) { return the_factory(); }
void ara_test_set_generation_range(ARAAPIGeneration low, ARAAPIGeneration high) { ensure(); cfg.low = low; cfg.high = high; }
void ara_test_set_transformation_flags(ARAPlaybackTransformationFlags flags) { ensure(); cfg.flags = flags; }
void ara_test_set_factory_struct_size(ARASize size) { ensure(); cfg.factory_size = size; }
void ara_test_hold_readers(int on) { ensure(); cfg.hold_readers = on; }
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

void ara_test_queue_notification(const char *kind, uintptr_t host_ref, int arg, double a, double b, int flags)
{
    static const char *const names[] = { "analysis", "source", "modification", "region", "document_data" };
    ensure();
    if (queue_count >= MAX_QUEUE) return;
    for (int i = 0; i < 5; ++i)
        if (kind && !strcmp(kind, names[i])) {
            Queued q; q.kind = i; q.host_ref = host_ref; q.arg = arg; q.a = a; q.b = b; q.flags = flags;
            queue[queue_count++] = q;
            return;
        }
}
void ara_test_queue_clear(void) { ensure(); queue_count = 0; }

int ara_test_content_present(void) { ensure(); return H.present[T_CONTENT]; }
int ara_test_playback_present(void) { ensure(); return H.present[T_PLAYBACK]; }
