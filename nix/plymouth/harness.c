/* Runs a Plymouth "script" theme with Plymouth's own interpreter and Plymouth
 * library, offscreen. Only Window, Sprite and Image are stood in for: sprites
 * are kept in a list and drawn with cairo and pango when a picture is asked
 * for. It stands in for plymouthd's calls, so that a theme's callbacks can be
 * tried without a boot, a display or a daemon.
 *
 * Usage: harness THEME_DIR SCRIPT WxH[,WxH...] MODE < commands
 */
#include <pango/pangocairo.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ply-boot-splash-plugin.h"
#include "script.h"
#include "script-execute.h"
#include "script-lib-math.h"
#include "script-lib-plymouth.h"
#include "script-lib-string.h"
#include "script-object.h"
#include "script-parse.h"

#include "script-lib-image.script.h"
#include "script-lib-sprite.script.h"

#define MOST 4096

typedef struct
{
        int              width, height;
        cairo_surface_t *surface;
        char            *text; /* what it says, if it is text */
        char            *file; /* or the file it was read from */
} image_t;

typedef struct
{
        int      x, y, z;
        double   opacity;
        image_t *image;
} sprite_t;

static sprite_t *sprites[MOST];
static int sprite_count;
static int widths[16], heights[16], display_count;
static double background[3];
static const char *theme_dir;
static bool capslock;
static int capslock_asked;
static script_obj_native_class_t *image_class, *sprite_class;

/* Taken by the Plymouth library, which declares it weak. */
bool ply_keyboard_get_capslock_state (ply_keyboard_t *keyboard)
{
        (void) keyboard;
        capslock_asked++;
        return capslock;
}

#define FAIL(...) do { fprintf (stderr, "harness: " __VA_ARGS__); fputc ('\n', stderr); exit (1); } while (0)

static void keep (script_obj_t *object) { (void) object; }

static int max_of (const int *values)
{
        int most = 0;
        for (int i = 0; i < display_count; i++)
                if (values[i] > most) most = values[i];
        return most;
}

static script_return_t image_object (image_t *image)
{
        return script_return_obj (script_obj_new_native (image, image_class));
}

static image_t *new_image (int width, int height)
{
        image_t *image = calloc (1, sizeof(image_t));
        image->width = width;
        image->height = height;
        image->surface = cairo_image_surface_create (CAIRO_FORMAT_ARGB32, width, height);
        return image;
}

static script_return_t image_new (script_state_t *state, void *data)
{
        char *name = script_obj_hash_get_string (state->local, "filename");
        char path[4096];
        snprintf (path, sizeof path, "%s/%s", theme_dir, name);
        cairo_surface_t *surface = cairo_image_surface_create_from_png (path);
        if (cairo_surface_status (surface) != CAIRO_STATUS_SUCCESS)
                FAIL ("the theme asks for %s, which cannot be read", name);
        image_t *image = calloc (1, sizeof(image_t));
        image->surface = surface;
        image->width = cairo_image_surface_get_width (surface);
        image->height = cairo_image_surface_get_height (surface);
        image->file = name;
        return image_object (image);
}

static script_return_t image_size (script_state_t *state, void *height)
{
        image_t *image = script_obj_as_native_of_class (state->this, image_class);
        if (!image) return script_return_obj_null ();
        return script_return_obj (script_obj_new_number (height ? image->height : image->width));
}

static script_return_t image_crop (script_state_t *state, void *data)
{
        image_t *from = script_obj_as_native_of_class (state->this, image_class);
        int x = script_obj_hash_get_number (state->local, "x");
        int y = script_obj_hash_get_number (state->local, "y");
        image_t *image = new_image (script_obj_hash_get_number (state->local, "width"),
                                    script_obj_hash_get_number (state->local, "height"));
        cairo_t *cr = cairo_create (image->surface);
        cairo_set_source_surface (cr, from->surface, -x, -y);
        cairo_paint (cr);
        cairo_destroy (cr);
        if (from->text) image->text = strdup (from->text);
        return image_object (image);
}

static script_return_t image_scale (script_state_t *state, void *data)
{
        image_t *from = script_obj_as_native_of_class (state->this, image_class);
        image_t *image = new_image (script_obj_hash_get_number (state->local, "width"),
                                    script_obj_hash_get_number (state->local, "height"));
        cairo_t *cr = cairo_create (image->surface);
        cairo_scale (cr, (double) image->width / from->width, (double) image->height / from->height);
        cairo_set_source_surface (cr, from->surface, 0, 0);
        cairo_paint (cr);
        cairo_destroy (cr);
        if (from->text) image->text = strdup (from->text);
        return image_object (image);
}

static script_return_t image_text (script_state_t *state, void *data)
{
        char *text = script_obj_hash_get_string (state->local, "text");
        char *font = script_obj_hash_get_string (state->local, "font");
        double red = script_obj_hash_get_number (state->local, "red");
        double green = script_obj_hash_get_number (state->local, "green");
        double blue = script_obj_hash_get_number (state->local, "blue");
        double alpha = script_obj_hash_get_number (state->local, "alpha");

        cairo_surface_t *probe = cairo_image_surface_create (CAIRO_FORMAT_ARGB32, 1, 1);
        cairo_t *cr = cairo_create (probe);
        PangoLayout *layout = pango_cairo_create_layout (cr);
        PangoFontDescription *description = pango_font_description_from_string (font);
        pango_layout_set_font_description (layout, description);
        pango_layout_set_text (layout, text, -1);
        int width, height;
        pango_layout_get_pixel_size (layout, &width, &height);
        pango_layout_set_width (layout, width * PANGO_SCALE);
        pango_layout_set_alignment (layout, PANGO_ALIGN_CENTER);
        pango_layout_get_pixel_size (layout, NULL, &height);

        image_t *image = new_image (width, height);
        image->text = text;
        cairo_t *draw = cairo_create (image->surface);
        cairo_set_source_rgba (draw, red, green, blue, alpha);
        pango_cairo_update_layout (draw, layout);
        pango_cairo_show_layout (draw, layout);
        cairo_destroy (draw);
        g_object_unref (layout);
        pango_font_description_free (description);
        cairo_destroy (cr);
        cairo_surface_destroy (probe);
        free (font);
        return image_object (image);
}

static script_return_t sprite_new (script_state_t *state, void *data)
{
        if (sprite_count == MOST) FAIL ("too many sprites");
        sprite_t *sprite = calloc (1, sizeof(sprite_t));
        sprite->opacity = 1;
        sprites[sprite_count++] = sprite;
        return script_return_obj (script_obj_new_native (sprite, sprite_class));
}

static script_return_t sprite_set_image (script_state_t *state, void *data)
{
        sprite_t *sprite = script_obj_as_native_of_class (state->this, sprite_class);
        script_obj_t *object = script_obj_hash_get_element (state->local, "image");
        script_obj_deref (&object);
        image_t *image = script_obj_as_native_of_class_name (object, "image");
        if (image && sprite) sprite->image = image;
        script_obj_unref (object);
        return script_return_obj_null ();
}

static script_return_t sprite_set (script_state_t *state, void *which)
{
        sprite_t *sprite = script_obj_as_native_of_class (state->this, sprite_class);
        double value = script_obj_hash_get_number (state->local, "value");
        if (!sprite) return script_return_obj_null ();
        switch ((int) (long) which) {
        case 0: sprite->x = value; break;
        case 1: sprite->y = value; break;
        case 2: sprite->z = value; break;
        default: sprite->opacity = value; break;
        }
        return script_return_obj_null ();
}

static script_return_t window_size (script_state_t *state, void *height)
{
        script_obj_t *index_obj = script_obj_hash_peek_element (state->local, "window");
        const int *values = height ? heights : widths;
        if (index_obj) {
                int index = script_obj_as_number (index_obj);
                script_obj_unref (index_obj);
                if (index < 0 || index >= display_count) return script_return_obj_null ();
                return script_return_obj (script_obj_new_number (values[index]));
        }
        return script_return_obj (script_obj_new_number (max_of (values)));
}

static script_return_t window_color (script_state_t *state, void *data)
{
        static const char *names[] = { "red", "green", "blue" };
        for (int c = 0; c < 3; c++) {
                int byte = 255 * script_obj_hash_get_number (state->local, names[c]);
                background[c] = byte / 255.0;
        }
        return script_return_obj_null ();
}

static void run_library (script_state_t *state, const char *source, const char *name)
{
        /* Kept for the process's life: the functions it defines live in it. */
        script_op_t *op = script_parse_string (source, name);
        if (!op) FAIL ("cannot parse %s", name);
        script_return_t ret = script_execute (state, op);
        script_obj_unref (ret.object);
}

static void setup_drawing (script_state_t *state)
{
        image_class = script_obj_native_class_new (keep, "image", NULL);
        sprite_class = script_obj_native_class_new (keep, "sprite", NULL);

        script_obj_t *image = script_obj_hash_get_element (state->global, "Image");
        script_add_native_function (image, "_New", image_new, NULL, "filename", NULL);
        script_add_native_function (image, "_Crop", image_crop, NULL, "x", "y", "width", "height", NULL);
        script_add_native_function (image, "_Scale", image_scale, NULL, "width", "height", NULL);
        script_add_native_function (image, "GetWidth", image_size, NULL, NULL);
        script_add_native_function (image, "GetHeight", image_size, (void *) 1, NULL);
        script_add_native_function (image, "_Text", image_text, NULL,
                                    "text", "red", "green", "blue", "alpha", "font", "align", NULL);
        script_obj_unref (image);
        run_library (state, script_lib_image_string, "script-lib-image.script");

        script_obj_t *sprite = script_obj_hash_get_element (state->global, "Sprite");
        script_add_native_function (sprite, "_New", sprite_new, NULL, NULL);
        script_add_native_function (sprite, "SetImage", sprite_set_image, NULL, "image", NULL);
        script_add_native_function (sprite, "SetX", sprite_set, (void *) 0, "value", NULL);
        script_add_native_function (sprite, "SetY", sprite_set, (void *) 1, "value", NULL);
        script_add_native_function (sprite, "SetZ", sprite_set, (void *) 2, "value", NULL);
        script_add_native_function (sprite, "SetOpacity", sprite_set, (void *) 3, "value", NULL);
        script_obj_unref (sprite);

        script_obj_t *window = script_obj_hash_get_element (state->global, "Window");
        script_add_native_function (window, "GetWidth", window_size, NULL, "window", NULL);
        script_add_native_function (window, "GetHeight", window_size, (void *) 1, "window", NULL);
        script_add_native_function (window, "SetBackgroundTopColor", window_color, NULL, "red", "green", "blue", NULL);
        script_add_native_function (window, "SetBackgroundBottomColor", window_color, NULL, "red", "green", "blue", NULL);
        script_obj_unref (window);
        run_library (state, script_lib_sprite_string, "script-lib-sprite.script");
}

static bool visible (const sprite_t *sprite)
{
        return sprite->image && sprite->opacity >= 0.011;
}

/* Nothing shown may reach past any display, each centered in the largest. */
static void check_bounds (void)
{
        for (int d = 0; d < display_count; d++) {
                int left = (max_of (widths) - widths[d]) / 2, top = (max_of (heights) - heights[d]) / 2;
                for (int i = 0; i < sprite_count; i++) {
                        sprite_t *s = sprites[i];
                        if (!visible (s)) continue;
                        if (s->x < left || s->y < top ||
                            s->x + s->image->width > left + widths[d] ||
                            s->y + s->image->height > top + heights[d])
                                FAIL ("%s at %d,%d (%dx%d) is off the %dx%d display",
                                      s->image->text ? s->image->text : s->image->file,
                                      s->x, s->y, s->image->width, s->image->height, widths[d], heights[d]);
                }
        }
}

/* What the first display shows, or the one asked for. */
static void picture (const char *path, int display)
{
        int width = widths[display], height = heights[display];
        int left = (max_of (widths) - width) / 2, top = (max_of (heights) - height) / 2;
        cairo_surface_t *surface = cairo_image_surface_create (CAIRO_FORMAT_RGB24, width, height);
        cairo_t *cr = cairo_create (surface);
        cairo_set_source_rgb (cr, background[0], background[1], background[2]);
        cairo_paint (cr);
        for (int z = -1; z < 100; z++)
                for (int i = 0; i < sprite_count; i++) {
                        sprite_t *s = sprites[i];
                        if (s->z != z || !visible (s)) continue;
                        cairo_set_source_surface (cr, s->image->surface, s->x - left, s->y - top);
                        cairo_paint_with_alpha (cr, s->opacity);
                }
        if (cairo_surface_write_to_png (surface, path) != CAIRO_STATUS_SUCCESS)
                FAIL ("cannot write %s", path);
        cairo_destroy (cr);
        cairo_surface_destroy (surface);
}

static bool shows_text (const char *part)
{
        for (int i = 0; i < sprite_count; i++)
                if (visible (sprites[i]) && sprites[i]->image->text && strstr (sprites[i]->image->text, part))
                        return true;
        return false;
}

static int shown_with_prefix (const char *prefix)
{
        int n = 0;
        for (int i = 0; i < sprite_count; i++)
                if (visible (sprites[i]) && sprites[i]->image->file &&
                    strncmp (sprites[i]->image->file, prefix, strlen (prefix)) == 0)
                        n++;
        return n;
}

/* The number of the mark's drawing on screen. */
static int mark_frame (void)
{
        for (int i = 0; i < sprite_count; i++) {
                int scale, frame;
                if (visible (sprites[i]) && sprites[i]->image->file &&
                    sscanf (sprites[i]->image->file, "mark-%d-%d.png", &scale, &frame) == 2)
                        return frame;
        }
        FAIL ("the mark is not on screen");
}

static void add_display (const char *size)
{
        if (sscanf (size, "%dx%d", &widths[display_count], &heights[display_count]) != 2)
                FAIL ("not a size: %s", size);
        display_count++;
}

/* A command is words separated by tabs. */
int main (int argc, char **argv)
{
        if (argc != 5) FAIL ("usage: harness THEME_DIR SCRIPT WxH[,WxH...] MODE");
        theme_dir = argv[1];
        char *sizes = strdup (argv[3]);
        for (char *size = strtok (sizes, ","); size; size = strtok (NULL, ",")) add_display (size);
        ply_boot_splash_mode_t mode = PLY_BOOT_SPLASH_MODE_BOOT_UP;
        if (!strcmp (argv[4], "shutdown")) mode = PLY_BOOT_SPLASH_MODE_SHUTDOWN;
        if (!strcmp (argv[4], "updates")) mode = PLY_BOOT_SPLASH_MODE_UPDATES;

        script_state_t *state = script_state_new (NULL);
        setup_drawing (state);
        script_lib_plymouth_data_t *plymouth =
                script_lib_plymouth_setup (state, mode, 50, (ply_keyboard_t *) 1);
        script_lib_math_setup (state);
        script_lib_string_setup (state);

        script_op_t *op = script_parse_file (argv[2]);
        if (!op) FAIL ("cannot parse %s", argv[2]);
        script_return_t ret = script_execute (state, op);
        script_obj_unref (ret.object);
        script_lib_plymouth_on_refresh (state, plymouth);
        check_bounds ();

        char line[4096];
        int number = 0;
        while (fgets (line, sizeof line, stdin)) {
                number++;
                line[strcspn (line, "\n")] = 0;
                char *word[3] = { "", "", "" };
                char *rest = line;
                for (int i = 0; i < 3 && rest; i++) word[i] = strsep (&rest, "\t");
                const char *c = word[0];
                if (!*c || *c == '#') continue;

                if (!strcmp (c, "refresh")) {
                        for (int i = atoi (word[1]); i > 0; i--)
                                script_lib_plymouth_on_refresh (state, plymouth);
                } else if (!strcmp (c, "password")) {
                        /* As plymouthd does it: the number of characters, and
                         * then the characters themselves to the prompt callback. */
                        script_lib_plymouth_on_display_password (state, plymouth, word[1], atoi (word[2]));
                        script_lib_plymouth_on_display_prompt (state, plymouth, word[1], "SECRET-TYPED", true);
                } else if (!strcmp (c, "question")) {
                        script_lib_plymouth_on_display_question (state, plymouth, word[1], word[2]);
                        script_lib_plymouth_on_display_prompt (state, plymouth, word[1], word[2], false);
                } else if (!strcmp (c, "normal")) {
                        script_lib_plymouth_on_display_normal (state, plymouth);
                } else if (!strcmp (c, "message")) {
                        script_lib_plymouth_on_display_message (state, plymouth, word[1]);
                } else if (!strcmp (c, "hide-message")) {
                        script_lib_plymouth_on_hide_message (state, plymouth, word[1]);
                } else if (!strcmp (c, "update")) {
                        script_lib_plymouth_on_system_update (state, plymouth, atoi (word[1]));
                } else if (!strcmp (c, "capslock")) {
                        capslock = atoi (word[1]);
                } else if (!strcmp (c, "display-add")) {
                        add_display (word[1]);
                        script_lib_plymouth_on_display_hotplug (state, plymouth);
                } else if (!strcmp (c, "display-remove")) {
                        display_count--;
                        script_lib_plymouth_on_display_hotplug (state, plymouth);
                } else if (!strcmp (c, "quit")) {
                        script_lib_plymouth_on_quit (state, plymouth);
                } else if (!strcmp (c, "shot")) {
                        picture (word[1], atoi (word[2]));
                } else if (!strcmp (c, "expect-text")) {
                        if (!shows_text (word[1])) FAIL ("line %d: no text \"%s\"", number, word[1]);
                } else if (!strcmp (c, "no-text")) {
                        if (shows_text (word[1])) FAIL ("line %d: text \"%s\" shows", number, word[1]);
                } else if (!strcmp (c, "expect-images")) {
                        int n = shown_with_prefix (word[1]);
                        if (n != atoi (word[2])) FAIL ("line %d: %d of %s, not %s", number, n, word[1], word[2]);
                } else if (!strcmp (c, "expect-frame")) {
                        if (mark_frame () != atoi (word[1]))
                                FAIL ("line %d: drawing %d, not %s", number, mark_frame (), word[1]);
                } else if (!strcmp (c, "trace")) {
                        /* The drawing after each of so many refresh calls. */
                        for (int i = atoi (word[1]); i > 0; i--) {
                                script_lib_plymouth_on_refresh (state, plymouth);
                                printf ("%d\n", mark_frame ());
                        }
                } else if (!strcmp (c, "capslock-forget")) {
                        capslock_asked = 0;
                } else if (!strcmp (c, "expect-capslock-unasked")) {
                        if (capslock_asked) FAIL ("line %d: Caps Lock was asked for", number);
                } else {
                        FAIL ("line %d: unknown command %s", number, c);
                }
                check_bounds ();
        }
        return 0;
}
