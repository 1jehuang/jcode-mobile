// Test-only NativeActivity: take the same Surface and input queue as GPUI,
// draw a flat background and drain events that miss the inline panels.
#include <android/native_activity.h>
#include <string.h>

static int input(int fd, int events, void *data) {
    AInputQueue *queue = data;
    AInputEvent *event;
    while (AInputQueue_getEvent(queue, &event) >= 0) {
        if (!AInputQueue_preDispatchEvent(queue, event)) AInputQueue_finishEvent(queue, event, 1);
    }
    return 1;
}
static void attach(ANativeActivity *activity, AInputQueue *queue) {
    AInputQueue_attachLooper(queue, ALooper_forThread(), ALOOPER_POLL_CALLBACK, input, queue);
}
static void detach(ANativeActivity *activity, AInputQueue *queue) {
    AInputQueue_detachLooper(queue);
}
static void draw(ANativeActivity *activity, ANativeWindow *window) {
    ANativeWindow_Buffer buffer;
    if (ANativeWindow_lock(window, &buffer, NULL) == 0) {
        size_t pixels = (size_t)buffer.stride * buffer.height;
        if (buffer.format == WINDOW_FORMAT_RGB_565) memset(buffer.bits, 0, 2 * pixels);
        if (buffer.format == WINDOW_FORMAT_RGBA_8888 || buffer.format == WINDOW_FORMAT_RGBX_8888)
            memset(buffer.bits, 0, 4 * pixels);
        ANativeWindow_unlockAndPost(window);
    }
}
void ANativeActivity_onCreate(ANativeActivity *activity, void *state, size_t size) {
    activity->callbacks->onNativeWindowRedrawNeeded = draw;
    activity->callbacks->onInputQueueCreated = attach;
    activity->callbacks->onInputQueueDestroyed = detach;
}

// Exercise the same JNI signature as production without linking a real chat.
JNIEXPORT jboolean JNICALL Java_org_jcode_mobile_InlineHtml_nativeHtmlDraft(
        JNIEnv *env, jclass owner, jstring text) {
    jclass fixture = (*env)->FindClass(env, "org/jcode/mobile/InlineHtmlTestActivity");
    jmethodID draft = (*env)->GetStaticMethodID(env, fixture, "recordDraft", "(Ljava/lang/String;)Z");
    return (*env)->CallStaticBooleanMethod(env, fixture, draft, text);
}
