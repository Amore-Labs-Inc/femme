/* femme_app.h: the C interface between FEMME and an app with its own screen.
 *
 * The same interface as the Rust crate femme-app-abi (src/lib.rs there has the full text of
 * every rule; a test keeps the numbers here equal to the ones there). An app is a shared
 * library that exports the seven functions at the end of this file. FEMME loads it, hands it
 * a surface inside FEMME's window and the feed (docs/femme-apps.md), forwards input, and
 * unloads it when the screen is closed.
 *
 * Rules for every function:
 *
 * - Version: FEMME calls femme_app_abi() first and refuses the library unless the answer is
 *   exactly FEMME_APP_ABI. Nothing else is called on a refused library.
 * - Threads: FEMME calls all seven from its UI thread, never two at once. The library draws
 *   on a thread of its own, so every function returns quickly; only femme_app_stop waits.
 * - Pointers FEMME passes (the FemmeSurface, feed text, a FemmeInput and its text) are
 *   borrowed for the call: copy what you keep. The windowing handles inside the FemmeSurface
 *   stay valid from femme_app_start until femme_app_stop has returned.
 * - The FemmeApp handle belongs to the library, from femme_app_start to femme_app_stop.
 *   One library runs one app at a time.
 * - Text is UTF-8 with a length, never NUL-terminated.
 * - Never let an exception or a panic cross these functions, and never exit the process.
 *   A library that cannot go on raises the intent {"v":1,"kind":"close","reason":"..."}.
 */
#ifndef FEMME_APP_H
#define FEMME_APP_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define FEMME_APP_ABI 1

/* FemmeSurface.kind. 4 to 7 are kept for AppKit, Win32, Android and UIKit. */
#define FEMME_SURFACE_WAYLAND 1
#define FEMME_SURFACE_XLIB 2
#define FEMME_SURFACE_XCB 3

/* libwayland-client objects. Do not read the display's default queue or close it. */
typedef struct FemmeWayland {
  void *display; /* struct wl_display * */
  void *surface; /* struct wl_surface *, already given a role and a place by the host */
} FemmeWayland;

typedef struct FemmeXlib {
  void *display;      /* Display *, XInitThreads already called */
  uint64_t window;    /* Window */
  uint64_t visual_id; /* VisualID, or 0 */
  int32_t screen;
} FemmeXlib;

typedef struct FemmeXcb {
  void *connection;   /* xcb_connection_t * */
  uint32_t window;    /* xcb_window_t */
  uint32_t visual_id; /* xcb_visualid_t, or 0 */
  int32_t screen;
} FemmeXcb;

/* Where the app draws. `kind` says which member of `handles` is set. */
typedef struct FemmeSurface {
  uint32_t kind;
  uint32_t reserved; /* 0 */
  union {
    FemmeWayland wayland;
    FemmeXlib xlib;
    FemmeXcb xcb;
    uint64_t reserved[6]; /* fixes the size, never read */
  } handles;
} FemmeSurface;

/* Physical pixels (what the GPU draws; 0 is taken as 1), and physical pixels per logical
 * pixel. */
typedef struct FemmeSize {
  uint32_t width;
  uint32_t height;
  float scale;
} FemmeSize;

/* FemmeInput.kind */
#define FEMME_INPUT_POINTER_MOVE 1
#define FEMME_INPUT_POINTER_DOWN 2
#define FEMME_INPUT_POINTER_UP 3
#define FEMME_INPUT_POINTER_LEAVE 4
#define FEMME_INPUT_WHEEL 5
#define FEMME_INPUT_PINCH 6 /* dx: change in scale, positive zooms in */
#define FEMME_INPUT_KEY_DOWN 7
#define FEMME_INPUT_KEY_UP 8
#define FEMME_INPUT_FOCUS_IN 9
#define FEMME_INPUT_FOCUS_OUT 10 /* treat every key as released */

/* FemmeInput.button */
#define FEMME_BUTTON_LEFT 1
#define FEMME_BUTTON_RIGHT 2
#define FEMME_BUTTON_MIDDLE 3
#define FEMME_BUTTON_BACK 4
#define FEMME_BUTTON_FORWARD 5

/* FemmeInput.wheel_unit */
#define FEMME_WHEEL_PIXELS 0
#define FEMME_WHEEL_LINES 1

/* FemmeInput.modifiers bits */
#define FEMME_MOD_SHIFT 1
#define FEMME_MOD_CTRL 2
#define FEMME_MOD_ALT 4
#define FEMME_MOD_SUPER 8

/* One input event. A field a kind does not use is zero. Positions are physical pixels from
 * the surface's top-left corner, y down. */
typedef struct FemmeInput {
  uint32_t kind;
  uint32_t modifiers;
  float x, y;          /* pointer move, down, up, wheel, pinch */
  float dx, dy;        /* wheel: right and "content moves down" are positive; pinch: dx */
  uint32_t button;     /* pointer down, up */
  uint32_t wheel_unit; /* wheel */
  uint32_t key;        /* key down, up: a FEMME_KEY_* (USB HID usage), or 0 */
  uint32_t repeat;     /* key down: 1 when the keyboard repeats a held key */
  const uint8_t *text; /* key down (key up too if known): the text typed, or NULL */
  size_t text_len;
} FemmeInput;

/* Keys by their place on the keyboard: USB HID keyboard usages (page 0x07). FEMME_KEY_W is
 * the key above FEMME_KEY_S on every layout; the letter it types is FemmeInput.text. */
#define FEMME_KEY_UNKNOWN          0x00
#define FEMME_KEY_A                0x04
#define FEMME_KEY_B                0x05
#define FEMME_KEY_C                0x06
#define FEMME_KEY_D                0x07
#define FEMME_KEY_E                0x08
#define FEMME_KEY_F                0x09
#define FEMME_KEY_G                0x0A
#define FEMME_KEY_H                0x0B
#define FEMME_KEY_I                0x0C
#define FEMME_KEY_J                0x0D
#define FEMME_KEY_K                0x0E
#define FEMME_KEY_L                0x0F
#define FEMME_KEY_M                0x10
#define FEMME_KEY_N                0x11
#define FEMME_KEY_O                0x12
#define FEMME_KEY_P                0x13
#define FEMME_KEY_Q                0x14
#define FEMME_KEY_R                0x15
#define FEMME_KEY_S                0x16
#define FEMME_KEY_T                0x17
#define FEMME_KEY_U                0x18
#define FEMME_KEY_V                0x19
#define FEMME_KEY_W                0x1A
#define FEMME_KEY_X                0x1B
#define FEMME_KEY_Y                0x1C
#define FEMME_KEY_Z                0x1D
#define FEMME_KEY_DIGIT1           0x1E
#define FEMME_KEY_DIGIT2           0x1F
#define FEMME_KEY_DIGIT3           0x20
#define FEMME_KEY_DIGIT4           0x21
#define FEMME_KEY_DIGIT5           0x22
#define FEMME_KEY_DIGIT6           0x23
#define FEMME_KEY_DIGIT7           0x24
#define FEMME_KEY_DIGIT8           0x25
#define FEMME_KEY_DIGIT9           0x26
#define FEMME_KEY_DIGIT0           0x27
#define FEMME_KEY_ENTER            0x28
#define FEMME_KEY_ESCAPE           0x29
#define FEMME_KEY_BACKSPACE        0x2A
#define FEMME_KEY_TAB              0x2B
#define FEMME_KEY_SPACE            0x2C
#define FEMME_KEY_MINUS            0x2D
#define FEMME_KEY_EQUAL            0x2E
#define FEMME_KEY_BRACKET_LEFT     0x2F
#define FEMME_KEY_BRACKET_RIGHT    0x30
#define FEMME_KEY_BACKSLASH        0x31
#define FEMME_KEY_SEMICOLON        0x33
#define FEMME_KEY_QUOTE            0x34
#define FEMME_KEY_BACKQUOTE        0x35
#define FEMME_KEY_COMMA            0x36
#define FEMME_KEY_PERIOD           0x37
#define FEMME_KEY_SLASH            0x38
#define FEMME_KEY_CAPS_LOCK        0x39
#define FEMME_KEY_F1               0x3A
#define FEMME_KEY_F2               0x3B
#define FEMME_KEY_F3               0x3C
#define FEMME_KEY_F4               0x3D
#define FEMME_KEY_F5               0x3E
#define FEMME_KEY_F6               0x3F
#define FEMME_KEY_F7               0x40
#define FEMME_KEY_F8               0x41
#define FEMME_KEY_F9               0x42
#define FEMME_KEY_F10              0x43
#define FEMME_KEY_F11              0x44
#define FEMME_KEY_F12              0x45
#define FEMME_KEY_PRINT_SCREEN     0x46
#define FEMME_KEY_SCROLL_LOCK      0x47
#define FEMME_KEY_PAUSE            0x48
#define FEMME_KEY_INSERT           0x49
#define FEMME_KEY_HOME             0x4A
#define FEMME_KEY_PAGE_UP          0x4B
#define FEMME_KEY_DELETE           0x4C
#define FEMME_KEY_END              0x4D
#define FEMME_KEY_PAGE_DOWN        0x4E
#define FEMME_KEY_ARROW_RIGHT      0x4F
#define FEMME_KEY_ARROW_LEFT       0x50
#define FEMME_KEY_ARROW_DOWN       0x51
#define FEMME_KEY_ARROW_UP         0x52
#define FEMME_KEY_NUM_LOCK         0x53
#define FEMME_KEY_NUMPAD_DIVIDE    0x54
#define FEMME_KEY_NUMPAD_MULTIPLY  0x55
#define FEMME_KEY_NUMPAD_SUBTRACT  0x56
#define FEMME_KEY_NUMPAD_ADD       0x57
#define FEMME_KEY_NUMPAD_ENTER     0x58
#define FEMME_KEY_NUMPAD1          0x59
#define FEMME_KEY_NUMPAD2          0x5A
#define FEMME_KEY_NUMPAD3          0x5B
#define FEMME_KEY_NUMPAD4          0x5C
#define FEMME_KEY_NUMPAD5          0x5D
#define FEMME_KEY_NUMPAD6          0x5E
#define FEMME_KEY_NUMPAD7          0x5F
#define FEMME_KEY_NUMPAD8          0x60
#define FEMME_KEY_NUMPAD9          0x61
#define FEMME_KEY_NUMPAD0          0x62
#define FEMME_KEY_NUMPAD_DECIMAL   0x63
#define FEMME_KEY_INTL_BACKSLASH   0x64
#define FEMME_KEY_CONTEXT_MENU     0x65
#define FEMME_KEY_CONTROL_LEFT     0xE0
#define FEMME_KEY_SHIFT_LEFT       0xE1
#define FEMME_KEY_ALT_LEFT         0xE2
#define FEMME_KEY_SUPER_LEFT       0xE3
#define FEMME_KEY_CONTROL_RIGHT    0xE4
#define FEMME_KEY_SHIFT_RIGHT      0xE5
#define FEMME_KEY_ALT_RIGHT        0xE6
#define FEMME_KEY_SUPER_RIGHT      0xE7

/* An intent is one JSON object: {"v":1,"kind":"open_app","app":"<id from the feed>"} or
 * {"v":1,"kind":"close","reason":"..."}. Never longer than this many bytes. */
#define FEMME_INTENT_MAX_LEN 1024

/* The running app: FEMME only passes it back. */
typedef struct FemmeApp FemmeApp;

/* The version this library was built against. Any thread, no side effects. */
uint32_t femme_app_abi(void);

/* Starts the app on `surface` and returns at once; the library draws on its own thread
 * until femme_app_stop. `feed_json` may be NULL (no feed yet). Returns NULL when it did not
 * start (unknown kind, null handles, already running): nothing is left behind.
 * A failure after the return is raised as a "close" intent. */
FemmeApp *femme_app_start(const FemmeSurface *surface, FemmeSize size,
                          const uint8_t *feed_json, size_t feed_len);

/* The surface is now this size and scale. NULL app: ignored. */
void femme_app_resize(FemmeApp *app, FemmeSize size);

/* One input event, in the order they happened. Unknown kind, NULL app or event: ignored. */
void femme_app_input(FemmeApp *app, const FemmeInput *event);

/* A newer feed: a whole answer of GET /api/apps/feed. Not a feed, or NULL app: ignored. */
void femme_app_feed(FemmeApp *app, const uint8_t *feed_json, size_t feed_len);

/* The oldest intent not yet handed over, written to `buf` (at most `cap` bytes). Returns its
 * length; 0 when there is none; more than `cap` when it did not fit (nothing written, it is
 * still waiting: call again with a larger buffer). FEMME calls this often. */
size_t femme_app_intent(FemmeApp *app, uint8_t *buf, size_t cap);

/* Stops the app. Returns only when the library no longer uses the surface and everything
 * is freed; `app` is invalid afterwards. NULL app: ignored. */
void femme_app_stop(FemmeApp *app);

#ifdef __cplusplus
}
#endif

#endif /* FEMME_APP_H */
