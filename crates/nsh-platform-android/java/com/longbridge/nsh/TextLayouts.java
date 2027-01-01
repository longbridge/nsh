package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.graphics.text.LineBreaker;
import android.text.Layout;
import android.text.PrecomputedText;
import android.text.Spannable;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.TextUtils;
import android.text.style.LeadingMarginSpan;
import android.text.style.LineHeightSpan;
import android.text.style.MetricAffectingSpan;
import android.text.TextDirectionHeuristic;
import android.text.TextDirectionHeuristics;
import android.text.style.AlignmentSpan;
import android.text.style.StrikethroughSpan;
import android.text.style.UnderlineSpan;
import android.view.Gravity;
import java.io.File;
import java.io.FileOutputStream;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;

/**
 * Text typesetting for the engine thread (crates/nsh-platform-android/src/text.rs).
 * Sizes cross the boundary in dp; layouts are made in px for drawing.
 */
final class TextLayouts {
    /** Encoded alignment values shared with `text.rs` (`encode_align`). */
    static final int ALIGN_AUTO = 0, ALIGN_LEFT = 1, ALIGN_CENTER = 2, ALIGN_RIGHT = 3, ALIGN_JUSTIFY = 4;

    private TextLayouts() {}

    /** Where registered font files are written (set by NshView). */
    static volatile File cacheDir;

    private static final class Face {
        /** The `wght` axis range, or the one weight of a static face. */
        final int minWeight, maxWeight;
        final boolean italic;
        final Typeface typeface;
        /** The font's file, for fallback chains and variable instances. */
        final File file;

        Face(int minWeight, int maxWeight, boolean italic, Typeface typeface, File file) {
            this.minWeight = minWeight;
            this.maxWeight = maxWeight;
            this.italic = italic;
            this.typeface = typeface;
            this.file = file;
        }

        boolean variable() {
            return minWeight < maxWeight;
        }

        /** The covered weight nearest to `weight`. */
        int nearest(int weight) {
            return Math.max(minWeight, Math.min(maxWeight, weight));
        }
    }

    private static final HashMap<String, List<Face>> FAMILIES = new HashMap<>();

    /**
     * The word that holds the character at UTF-16 offset {@code at} of {@code text}, as the
     * system's text views find it ({@code BreakIterator}, with its Chinese and Japanese
     * dictionaries): its start in the high 32 bits and its end in the low ones.
     */
    static long wordAt(String text, int at) {
        java.text.BreakIterator words = java.text.BreakIterator.getWordInstance();
        words.setText(text);
        int end = words.following(at);
        int start = end == java.text.BreakIterator.DONE ? end : words.previous();
        if (start == java.text.BreakIterator.DONE) return -1;
        return ((long) start << 32) | end;
    }

    /** Registers a font file; returns an error message, or null. */
    static String registerFont(String family, byte[] data, int minWeight, int maxWeight, boolean italic) {
        try {
            File dir = new File(cacheDir, "nsh-fonts");
            dir.mkdirs();
            File file = new File(dir, Integer.toHexString(java.util.Arrays.hashCode(data)) + ".ttf");
            if (!file.exists()) {
                try (FileOutputStream out = new FileOutputStream(file)) {
                    out.write(data);
                }
            }
            Typeface typeface = Typeface.createFromFile(file);
            synchronized (FAMILIES) {
                List<Face> faces = FAMILIES.computeIfAbsent(family, k -> new ArrayList<>());
                for (Face face : faces) {
                    if (file.equals(face.file)) return null;
                }
                faces.add(new Face(minWeight, maxWeight, italic, typeface, file));
            }
            // Resolutions made before this font existed are stale.
            synchronized (RESOLVED) {
                RESOLVED.clear();
                VARIED.evictAll();
                fontGeneration++;
            }
            return null;
        } catch (Exception e) {
            return String.valueOf(e);
        }
    }

    /** Resolved typefaces by family, weight and italic. */
    private static final HashMap<String, Typeface> RESOLVED = new HashMap<>();
    /** Counts the fonts registered, under {@link #RESOLVED}'s lock. */
    private static int fontGeneration;

    /** As {@link #RESOLVED}, with variable font axes. Bounded: an app may set a new value on every update. */
    private static final android.util.LruCache<String, Typeface> VARIED = new android.util.LruCache<>(64);

    /**
     * How much heavier the user wants text ("Bold text",
     * {@link #weightAdjustment}), 0 for as it is: added to every weight
     * NSH's own text is laid out and drawn in. The system's, so one for the
     * process.
     */
    static volatile int weightAdjustment;

    /** What Android 12 and later adds to a {@code TextView}'s weights as {@code config} has it, 0 for nothing. */
    static int weightAdjustment(android.content.res.Configuration config) {
        if (android.os.Build.VERSION.SDK_INT < 31) return 0;
        int adjustment = config.fontWeightAdjustment;
        return adjustment == android.content.res.Configuration.FONT_WEIGHT_ADJUSTMENT_UNDEFINED ? 0 : adjustment;
    }

    /** {@code weight} as it is drawn: with {@link #weightAdjustment}. */
    private static int adjusted(int weight) {
        int adjustment = weightAdjustment;
        return adjustment == 0 ? weight : clamp(weight + adjustment);
    }

    /** The typeface NSH's own text of a style is drawn with: {@link #plainTypeface}, as heavy as the user wants text. */
    static Typeface typeface(String family, int weight, boolean italic, String axes) {
        return plainTypeface(family, adjusted(weight), italic, axes);
    }

    /** {@link #typeface(String, int, boolean, String)} without variable font axes. */
    static Typeface typeface(String family, int weight, boolean italic) {
        return plainTypeface(family, adjusted(weight), italic);
    }

    /**
     * {@link #plainTypeface(String, int, boolean)} with variable font axes set, in
     * Android's syntax ({@code 'GRAD' 150, 'wdth' 75}); null for none.
     */
    static Typeface plainTypeface(String family, int weight, boolean italic, String axes) {
        if (axes == null) return plainTypeface(family, weight, italic);
        String key = family + '/' + weight + (italic ? "i" : "") + '/' + axes;
        int generation;
        synchronized (RESOLVED) {
            Typeface cached = VARIED.get(key);
            if (cached != null) return cached;
            generation = fontGeneration;
        }
        Typeface resolved = resolve(family, weight, italic, axes);
        synchronized (RESOLVED) {
            if (generation == fontGeneration) VARIED.put(key, resolved);
        }
        return resolved;
    }

    /**
     * The typeface of a family (registered, system or default) at a weight,
     * whatever the user's bold text: what a {@code TextView}, which makes its
     * typeface heavier itself, is given.
     */
    static Typeface plainTypeface(String family, int weight, boolean italic) {
        String key = family + '/' + weight + (italic ? "i" : "");
        synchronized (RESOLVED) {
            Typeface cached = RESOLVED.get(key);
            if (cached != null) return cached;
        }
        Typeface resolved = resolve(family, weight, italic, null);
        synchronized (RESOLVED) {
            RESOLVED.put(key, resolved);
        }
        return resolved;
    }

    /**
     * The typeface of a `fontFamily` list (`"Brand, 'Noto Sans SC', sans-serif"`):
     * the first family Android has, registered, generic or installed. When
     * that one is registered, the list's registered families after it are
     * its fallbacks for the characters it lacks (Android 10+), before the
     * system's.
     */
    private static Typeface resolve(String family, int weight, boolean italic, String axes) {
        List<Family> names = families(family);
        for (int i = 0; i < names.size(); i++) {
            Face face = registered(names.get(i).name, weight, italic);
            if (face != null) {
                Typeface chained = chained(face, names.subList(i + 1, names.size()), weight, italic, axes);
                if (chained != null) return chained;
                int nearest = face.nearest(weight);
                Typeface typeface = face.variable() || (axes != null && face.file != null)
                        ? instance(face, nearest, axes) : face.typeface;
                // Exact faces are used as is; others are synthesized.
                if (nearest == weight && face.italic == italic) return typeface;
                return weighted(typeface, nearest, face.italic, weight, italic);
            }
            Typeface base = installed(names.get(i));
            if (base != null) return varied(weighted(base, 400, false, weight, italic), weight, axes);
        }
        return varied(weighted(Typeface.DEFAULT, 400, false, weight, italic), weight, axes);
    }

    /** A system typeface with variable font axes set, as `Paint` sets them; as it is when it has none of them. */
    private static Typeface varied(Typeface typeface, int weight, String axes) {
        if (axes == null) return typeface;
        Paint paint = new Paint();
        paint.setTypeface(typeface);
        paint.setFontVariationSettings(settings(weight, axes));
        return paint.getTypeface();
    }

    /**
     * `base`, a face of `baseWeight` and `baseItalic`, at a weight and style.
     * Android 9+ takes any weight. Before it, the default family takes the
     * nearest of Roboto's named weights (thin, light, regular, medium, bold,
     * black), and other faces get bold and italic synthesized only where
     * they are lighter or upright, so a bold file is not thickened again.
     */
    static Typeface weighted(Typeface base, int baseWeight, boolean baseItalic, int weight, boolean italic) {
        if (android.os.Build.VERSION.SDK_INT >= 28) return Typeface.create(base, clamp(weight), italic);
        if (base == Typeface.DEFAULT) {
            String named = robotoFamily(weight);
            if (named != null) {
                Typeface typeface = Typeface.create(named, italic ? Typeface.ITALIC : Typeface.NORMAL);
                // A ROM without the alias gives its default: synthesize instead.
                if (typeface != null && !typeface.equals(Typeface.DEFAULT)) return typeface;
            }
        }
        boolean bold = weight >= 600 && baseWeight < 600;
        boolean slanted = italic && !baseItalic;
        if (!bold && !slanted) return base;
        return Typeface.create(base, bold ? (slanted ? Typeface.BOLD_ITALIC : Typeface.BOLD) : Typeface.ITALIC);
    }

    /**
     * Roboto's family alias nearest to a weight, as CSS matches a missing
     * weight (lighter first below 400, heavier first from 500), or null
     * where the regular face with or without bold is nearest (400, 600, 700).
     */
    private static String robotoFamily(int weight) {
        if (weight < 250) return "sans-serif-thin";
        if (weight < 350) return "sans-serif-light";
        if (weight < 500) return null;
        if (weight < 600) return "sans-serif-medium";
        if (weight < 800) return null;
        return "sans-serif-black";
    }

    /**
     * The families of a `fontFamily` list, trimmed and unquoted, in order: a
     * quoted name runs to its closing quote, commas and `\` escapes included
     * (`'ACME, Inc'`, `"A\"B"`), as `nsh_core::font_families` reads it. A
     * quoted name is always a family's name, never a generic family
     * (`"serif"`), as in CSS.
     */
    private static List<Family> families(String list) {
        List<Family> out = new ArrayList<>();
        if (list == null) return out;
        int i = 0, n = list.length();
        while (i < n) {
            while (i < n && Character.isWhitespace(list.charAt(i))) i++;
            if (i >= n) break;
            char c = list.charAt(i);
            String name;
            int comma;
            boolean quoted = c == '"' || c == '\'';
            if (quoted) {
                // To the unescaped closing quote (or the end, unclosed); what
                // follows it up to the next comma is not part of the name.
                StringBuilder decoded = new StringBuilder();
                int p = i + 1;
                while (p < n) {
                    char ch = list.charAt(p);
                    if (ch == '\\') {
                        p++;
                        if (p < n) {
                            decoded.append(list.charAt(p));
                            p++;
                        } else {
                            decoded.append('\\');
                        }
                    } else if (ch == c) {
                        p++;
                        break;
                    } else {
                        decoded.append(ch);
                        p++;
                    }
                }
                name = decoded.toString().trim();
                comma = list.indexOf(',', p);
            } else {
                comma = list.indexOf(',', i);
                name = list.substring(i, comma < 0 ? n : comma).trim();
            }
            i = comma < 0 ? n : comma + 1;
            if (!name.isEmpty()) out.add(new Family(name, quoted));
        }
        return out;
    }

    /** A family of a `fontFamily` list; `quoted` names are never generic. */
    private static final class Family {
        final String name;
        final boolean quoted;

        Family(String name, boolean quoted) {
            this.name = name;
            this.quoted = quoted;
        }
    }

    /** The registered face of `family` nearest to the weight and style, or null. */
    private static Face registered(String family, int weight, boolean italic) {
        synchronized (FAMILIES) {
            List<Face> faces = FAMILIES.get(family);
            if (faces == null) return null;
            Face best = null;
            int bestScore = Integer.MAX_VALUE;
            for (Face f : faces) {
                int score = Math.abs(f.nearest(weight) - weight) + (f.italic == italic ? 0 : 1000);
                if (score < bestScore) {
                    best = f;
                    bestScore = score;
                }
            }
            return best;
        }
    }

    /** A generic or installed family's typeface, or null when Android has none. */
    private static Typeface installed(Family name) {
        String family = name.name;
        // CSS generic families (`font-mono`, `font-serif`), unquoted.
        switch (name.quoted ? "" : family) {
            case "system-ui": case "sans-serif": case "ui-sans-serif": case "-apple-system":
            case "BlinkMacSystemFont":
                return Typeface.DEFAULT;
            case "monospace": case "ui-monospace":
                return Typeface.MONOSPACE;
            case "serif": case "ui-serif":
                return Typeface.SERIF;
            default:
                if (family.isEmpty()) return null;
                Typeface typeface = Typeface.create(family, Typeface.NORMAL);
                // A family Android does not have is its default typeface.
                return typeface == null || typeface.equals(Typeface.DEFAULT) ? null : typeface;
        }
    }

    /**
     * `primary` with the registered families of `rest` as its fallbacks,
     * then the system's (the first generic family of `rest`, else
     * sans-serif); null before Android 10, when there is nothing to chain
     * (no such families and a sans-serif system fallback), or when a font
     * file does not load.
     */
    private static Typeface chained(Face primary, List<Family> rest, int weight, boolean italic, String axes) {
        if (android.os.Build.VERSION.SDK_INT < 29 || primary.file == null) return null;
        List<Face> others = new ArrayList<>();
        String system = "sans-serif";
        boolean generic = false;
        for (Family family : rest) {
            Face face = registered(family.name, weight, italic);
            if (face != null && face.file != null && face != primary) {
                others.add(face);
            } else if (!generic && !family.quoted) {
                switch (family.name) {
                    case "monospace": case "ui-monospace": system = "monospace"; generic = true; break;
                    case "serif": case "ui-serif": system = "serif"; generic = true; break;
                    case "system-ui": case "sans-serif": case "ui-sans-serif": generic = true; break;
                    default: break;
                }
            }
        }
        // A trailing generic family still sets the system fallback.
        if (others.isEmpty() && system.equals("sans-serif")) return null;
        try {
            Typeface.CustomFallbackBuilder builder = new Typeface.CustomFallbackBuilder(fontFamily(primary, weight, axes));
            for (Face face : others) builder.addCustomFallback(fontFamily(face, weight, axes));
            builder.setSystemFallback(system);
            builder.setStyle(new android.graphics.fonts.FontStyle(clamp(weight),
                    italic ? android.graphics.fonts.FontStyle.FONT_SLANT_ITALIC
                            : android.graphics.fonts.FontStyle.FONT_SLANT_UPRIGHT));
            return builder.build();
        } catch (Exception e) {
            return null;
        }
    }

    /** A registered face at `weight` as a font family of one font (Android 10+). */
    @TargetApi(29)
    private static android.graphics.fonts.FontFamily fontFamily(Face face, int weight, String axes)
            throws java.io.IOException {
        int nearest = face.nearest(weight);
        android.graphics.fonts.Font.Builder builder = new android.graphics.fonts.Font.Builder(face.file);
        if (face.variable() || axes != null) builder.setFontVariationSettings(settings(nearest, axes));
        android.graphics.fonts.Font font = builder
                .setWeight(clamp(nearest))
                .setSlant(face.italic ? android.graphics.fonts.FontStyle.FONT_SLANT_ITALIC
                        : android.graphics.fonts.FontStyle.FONT_SLANT_UPRIGHT)
                .build();
        return new android.graphics.fonts.FontFamily.Builder(font).build();
    }

    /** A variable face at `weight`: Android alone leaves the `wght` axis at its default. */
    private static Typeface instance(Face face, int weight, String axes) {
        Typeface typeface = new Typeface.Builder(face.file)
                .setFontVariationSettings(settings(weight, axes))
                .setWeight(clamp(weight))
                .setItalic(face.italic)
                .build();
        return typeface != null ? typeface : face.typeface;
    }

    /**
     * Whether a paint keeps the axes set on it, apart from its typeface (Android 16+, in apps that target it),
     * instead of making a typeface with them.
     */
    private static final class PaintAxes {
        static final boolean HELD;

        static {
            Paint paint = new Paint();
            paint.setFontVariationSettings("'wght' 900");
            HELD = android.os.Build.VERSION.SDK_INT >= 36 && paint.getTypeface() == null
                    && paint.getFontVariationSettings() != null;
        }
    }

    /** The axes a paint itself has to be given for `axes` ({@link PaintAxes}); null when the typeface has them. */
    static String paintAxes(int weight, String axes) {
        return axes != null && PaintAxes.HELD ? settings(adjusted(weight), axes) : null;
    }

    /** The axes of a font at `weight`: `axes` (may be null), whose own `wght` wins, as in CSS. */
    private static String settings(int weight, String axes) {
        if (axes != null && axes.contains("'wght'")) return axes;
        return "'wght' " + weight + (axes == null ? "" : ", " + axes);
    }

    private static int clamp(int weight) {
        return Math.max(1, Math.min(1000, weight));
    }

    // Span ints: start, end, weight, flags, color, decoration color, family,
    // feature settings index, decoration style, background color, background
    // node, variable font axes index. Floats: size, line height, letter spacing, decoration thickness,
    // underline offset, background radius.
    private static final int SPAN_INTS = 12;
    private static final int SPAN_FLOATS = 9;
    private static final int ITALIC = 1;
    private static final int UNDERLINE = 2;
    private static final int STRIKE = 4;
    private static final int BACKGROUND = 16;
    private static final int HIDDEN = 32;

    static final class Prepared {
        final CharSequence text;
        final TextPaint paint;
        final Layout.Alignment alignment;
        final boolean justify;
        /** Drawn with {@link SameLines} (see {@link TextLayouts#drawLayout}). */
        final boolean drawnBySameLines;
        /** A paragraph is aligned to its end (`textAlign: "right"` on left to
         * right text): an {@code AlignmentSpan}, which {@link #alignment}
         * does not show. */
        final boolean endAligned;
        final int maxLines;
        final TextUtils.TruncateAt ellipsize;
        final float density;
        /** How far each paragraph's first line starts in, in pixels: its leading margin, which is whole. */
        final int indent;
        /** The paragraph's line height in pixels (its strut's), or 0. */
        float lineHeightPx;
        /** Natural width (px), computed once. */
        private int desired = -1;
        /** The last {@link TextLayouts#measure} answers, by pixel width: the
         * layout measures a text a few times at the same width (its natural
         * one, a box as wide or wider), and a batch measures it once ahead
         * (`prepare_batch`). */
        private final int[] measuredWidths = {-1, -1};
        private final long[] measuredSizes = new long[2];
        private int nextMeasured;
        /** Recent layouts by width: measuring and the final layout reuse them. */
        private final StaticLayout[] layouts = new StaticLayout[4];
        private int next;
        /** The final layouts {@link #geometry} answered for, and its layout for each. */
        private final Layout[] drawn = new Layout[4];
        private final Layout[] geometries = new Layout[4];
        private int nextGeometry;

        final TextDirectionHeuristic direction;
        /** Its lines were broken over a {@link JoinedText}. */
        final boolean joined;

        Prepared(CharSequence text, TextPaint paint, Layout.Alignment alignment, boolean justify,
                 boolean endAligned, int maxLines, TextUtils.TruncateAt ellipsize, float density,
                 int indent, TextDirectionHeuristic direction, boolean joined) {
            this.direction = direction;
            this.joined = joined;
            this.text = text;
            this.paint = paint;
            this.alignment = alignment;
            this.justify = justify;
            boolean spaced = false;
            if (android.os.Build.VERSION.SDK_INT >= 35 && !justify && text instanceof PrecomputedText) {
                for (FontSpan f : ((Spanned) text).getSpans(0, text.length(), FontSpan.class)) spaced |= f.spacingPx != 0;
            }
            this.drawnBySameLines = spaced;
            this.endAligned = endAligned;
            this.maxLines = maxLines;
            this.ellipsize = ellipsize;
            this.density = density;
            this.indent = indent;
        }

        int desired() {
            if (desired < 0) {
                float w;
                if (android.os.Build.VERSION.SDK_INT >= 29 && text instanceof PrecomputedText && singleParagraph() && !hasTab()) {
                    // Already measured: no shaping again. The first line's
                    // margin has to fit beside the text too.
                    w = ((PrecomputedText) text).getWidth(0, text.length()) + (text.length() > 0 ? indent : 0);
                } else {
                    // Takes tabs to their stops, which the measured advances
                    // do not, and counts the margin itself.
                    w = Layout.getDesiredWidth(text, paint);
                }
                // Minikin gives each glyph half the letter spacing on both
                // sides and trims the halves at line edges: a negative
                // spacing (`tracking-tight`) makes a line wider than its sum
                // of advances, and text laid out at that sum wraps.
                desired = wholeWidth(w);
            }
            return desired;
        }

        /**
         * The whole pixels a line of {@code advances} takes with {@link #negativeSpacing} added back. The sum is often a
         * whole number that float rounding puts slightly lower or higher. Rounded up from the lower one, the line would
         * not fit: a thousandth of a pixel is added first.
         */
        int wholeWidth(float advances) {
            float spacing = negativeSpacing();
            return (int) Math.ceil(spacing > 0 ? advances + spacing + 1e-3f : advances);
        }

        /** The largest negative letter spacing of any run, as positive px. */
        private float negativeSpacing() {
            float most = Math.max(0, -paint.getLetterSpacing() * paint.getTextSize());
            if (text instanceof Spanned) {
                Spanned spanned = (Spanned) text;
                for (FontSpan f : spanned.getSpans(0, text.length(), FontSpan.class)) most = Math.max(most, -f.spacingPx);
            }
            return most;
        }

        private boolean singleParagraph() {
            // The string itself: `TextUtils.indexOf` asks a `PrecomputedText` for one character at a time.
            return text.toString().indexOf('\n') < 0;
        }

        private boolean hasTab() {
            return text.toString().indexOf('\t') >= 0;
        }

        /** Whether {@link #lineWidth} reads the measured widths (-1: not known yet). */
        private int measuredLines = -1;

        /**
         * The width of line {@code line} of {@code l}, a layout of this text,
         * as {@code getLineWidth}. That shapes the line again, a whole
         * paragraph's worth on every key while it is edited (#4999); a
         * {@code PrecomputedText} (Android 10 on) has the widths already. Its
         * sum of advances is the line's extent where nothing else moves the
         * line's ends: no first-line margin, tab, justification, letter
         * spacing (trimmed at a line's edges) or ellipsis.
         */
        float lineWidth(Layout l, int line) {
            if (measuredLines < 0) measuredLines = measuresLines() ? 1 : 0;
            if (measuredLines == 0 || l.getEllipsisCount(line) > 0) return l.getLineWidth(line);
            return ((PrecomputedText) text).getWidth(l.getLineStart(line), l.getLineEnd(line));
        }

        private boolean measuresLines() {
            if (android.os.Build.VERSION.SDK_INT < 29 || !(text instanceof PrecomputedText)) return false;
            if (justify || indent != 0 || !singleParagraph() || hasTab()) return false;
            if (paint.getLetterSpacing() != 0) return false;
            Spanned spanned = (Spanned) text;
            if (spanned.getSpans(0, text.length(), LeadingMarginSpan.class).length > 0) return false;
            for (FontSpan f : spanned.getSpans(0, text.length(), FontSpan.class)) if (f.spacingPx != 0) return false;
            return true;
        }

        StaticLayout layout(int widthPx) {
            widthPx = Math.max(0, widthPx);
            for (StaticLayout l : layouts) if (l != null && l.getWidth() == widthPx) return l;
            StaticLayout l = build(text, widthPx);
            layouts[next] = l;
            next = (next + 1) % layouts.length;
            return l;
        }

        /**
         * The layout of {@code source} (the text, or its spans without the
         * measurement) at {@code widthPx}, with this text's settings.
         */
        StaticLayout build(CharSequence source, int widthPx) {
            StaticLayout l = buildOnce(source, widthPx, widthPx);
            if (maxLines <= 0 || ellipsize != TextUtils.TruncateAt.END) return l;
            // StaticLayout ends an ellipsized line wherever its measurement
            // lands, after a space too: "for the catalogue …". An end
            // ellipsis follows no whitespace, as on every other backend: the
            // line is laid out again with room for the word and its
            // ellipsis but not the space after it, so the cut falls at the
            // end of the word.
            int line = l.getLineCount() - 1;
            if (line < 0 || l.getEllipsisCount(line) == 0) return l;
            int start = l.getLineStart(line);
            int cut = start + l.getEllipsisStart(line);
            int word = cut;
            while (word > start && isSpace(source.charAt(word - 1))) word--;
            if (word == cut) return l;
            // The room the cut needs at the word is between the word and an
            // ellipsis and the same with the first whitespace character:
            // a few pixels. The ellipsis StaticLayout measures is not
            // always the paint's, so start from that estimate and step on
            // the cut's side.
            int room = (int) Math.ceil(Layout.getDesiredWidth(source, start, word, paint) + paint.measureText("\u2026"));
            for (int tries = 0; tries < 10; tries++) {
                StaticLayout again = buildOnce(source, widthPx, room);
                int last = again.getLineCount() - 1;
                int at = last == line && again.getEllipsisCount(last) > 0
                        ? again.getLineStart(last) + again.getEllipsisStart(last) : Integer.MAX_VALUE;
                if (at == word) return again;
                room += at < word ? 1 : -1;
            }
            // No cut at the word: one inside it would be worse than the whitespace.
            return l;
        }

        StaticLayout buildOnce(CharSequence source, int widthPx, int ellipsizedPx) {
            // Break strategy and hyphenation match the PrecomputedText params,
            // so the builder reuses its glyph measurements. LineBreaker's
            // constants are the setters' type (Android Lint) and equal
            // Layout's; javac inlines them, so API 26-28 never load the class.
            // `SameLines` answers positions with these lines but `Layout`'s
            // own arithmetic: it relies on no line spacing, hyphenation or
            // indents here (`StaticLayout` keeps those in hidden fields).
            StaticLayout.Builder b = StaticLayout.Builder.obtain(source, 0, source.length(), paint, widthPx)
                    .setAlignment(alignment)
                    .setTextDirection(direction)
                    .setIncludePad(false)
                    .setLineSpacing(0f, 1f)
                    .setBreakStrategy(LineBreaker.BREAK_STRATEGY_SIMPLE)
                    .setHyphenationFrequency(Layout.HYPHENATION_FREQUENCY_NONE);
            if (android.os.Build.VERSION.SDK_INT >= 35) {
                // `obtain` hands out pooled builders and does not reset these
                // two: a TextView in an app targeting 35 or later leaves them
                // on, and lines would then break by the glyphs' ink, wider
                // than the advances the text was measured by ("Wor" / "k").
                b.setUseBoundsForWidth(false);
                b.setShiftDrawingOffsetForStartOverhang(false);
            }
            if (justify) b.setJustificationMode(LineBreaker.JUSTIFICATION_MODE_INTER_WORD);
            if (maxLines > 0) {
                b.setMaxLines(maxLines);
                if (ellipsize != null) b.setEllipsize(ellipsize).setEllipsizedWidth(Math.max(0, ellipsizedPx));
            }
            return b.build();
        }

        /**
         * The layout to ask where characters are in a final layout {@code l}
         * of this text (see {@link TextLayouts#geometry}): {@code l}'s lines
         * over the same spans without the {@code PrecomputedText}, once per
         * final layout. Kept here, beside {@link #layouts}, so it goes when
         * this text does; it reads the {@code l} given, which may have left
         * the recent layouts while a view still shows it.
         *
         * <p>It takes {@code l}'s lines as they are ({@link SameLines}): laying
         * the spans out again shaped the whole paragraph a second time, on
         * every key while it is edited (#4999). A position asked of it shapes
         * only the runs of its line, as on any layout over plain spans.
         * Justified text is laid out again: the stretch between words is the
         * layout's own, which a {@code Layout} outside the platform cannot set.
         */
        Layout geometry(Layout l) {
            synchronized (geometries) {
                for (int i = 0; i < geometries.length; i++) if (drawn[i] == l) return geometries[i];
            }
            Layout g;
            if (justify) {
                SpannableString spans = new SpannableString(l.getText());
                g = build(joined ? new JoinedText(spans, 0) : spans, l.getWidth());
                // Same spans, same width: the same lines. Were they not, offsets
                // would not mean the same places; the drawn layout answers then.
                boolean same = g.getLineCount() == l.getLineCount();
                for (int i = 0; same && i < l.getLineCount(); i++) same = g.getLineStart(i) == l.getLineStart(i);
                if (!same) g = l;
            } else {
                g = new SameLines(l);
            }
            synchronized (geometries) {
                for (int i = 0; i < geometries.length; i++) if (drawn[i] == l) return geometries[i];
                drawn[nextGeometry] = l;
                geometries[nextGeometry] = g;
                nextGeometry = (nextGeometry + 1) % geometries.length;
            }
            return g;
        }
    }

    /**
     * The lines of a layout over a {@code PrecomputedText}, over a copy of its
     * spans without the measurement: positions come out of Android's
     * {@code TextLine} like on any layout over plain spans, measuring the runs
     * of the line asked (see {@link TextLayouts#geometry}), and no line is
     * broken or paragraph shaped again. Everything about a line (where it
     * starts, its height, bidirectional runs, tabs, ellipsis) is the drawn
     * layout's; alignment, leading margins and tab stops Android reads from
     * the spans, the same ones.
     */
    static final class SameLines extends Layout {
        private final Layout lines;

        SameLines(Layout lines) {
            super(new SpannableString(lines.getText()), lines.getPaint(), lines.getWidth(), lines.getAlignment(),
                    lines.getSpacingMultiplier(), lines.getSpacingAdd());
            this.lines = lines;
        }

        @Override public int getLineCount() { return lines.getLineCount(); }
        @Override public int getLineTop(int line) { return lines.getLineTop(line); }
        @Override public int getLineDescent(int line) { return lines.getLineDescent(line); }
        @Override public int getLineStart(int line) { return lines.getLineStart(line); }
        @Override public int getParagraphDirection(int line) { return lines.getParagraphDirection(line); }
        @Override public boolean getLineContainsTab(int line) { return lines.getLineContainsTab(line); }
        @Override public Directions getLineDirections(int line) { return lines.getLineDirections(line); }
        @Override public int getTopPadding() { return lines.getTopPadding(); }
        @Override public int getBottomPadding() { return lines.getBottomPadding(); }
        @Override public int getEllipsisStart(int line) { return lines.getEllipsisStart(line); }
        @Override public int getEllipsisCount(int line) { return lines.getEllipsisCount(line); }
        @Override public int getEllipsizedWidth() { return lines.getEllipsizedWidth(); }
    }

    /**
     * Kept in the spans of a prepared text, so that a final layout, which is
     * all a view and a hit test have, reaches the {@link Prepared} it came
     * from through its text. The text holds it, not a static map: nothing
     * outside the layout, the text and the {@code Prepared} holds any of them.
     */
    private static final class Owner {
        Prepared prepared;
    }

    /**
     * The lines of a final layout {@code l} that show: at most its text's line limit. With an ellipsis
     * {@code StaticLayout} stops there itself; cut without one (`text-clip`) it lays out every line.
     */
    static int shownLines(Layout l) {
        int count = l.getLineCount();
        CharSequence text = l.getText();
        if (!(text instanceof Spanned)) return count;
        Owner[] owner = ((Spanned) text).getSpans(0, text.length(), Owner.class);
        if (owner.length == 0 || owner[0].prepared == null || owner[0].prepared.maxLines <= 0) return count;
        return Math.min(count, owner[0].prepared.maxLines);
    }

    /** Whether a final layout {@code l} is of justified text: its lines spread past their runs' advances. */
    static boolean justified(Layout l) {
        CharSequence text = l.getText();
        if (!(text instanceof Spanned)) return false;
        Owner[] owner = ((Spanned) text).getSpans(0, text.length(), Owner.class);
        return owner.length > 0 && owner[0].prepared != null && owner[0].prepared.justify;
    }

    /**
     * The layout to ask where characters are in a final layout {@code l}: the
     * same text, spans and width laid out without the {@code PrecomputedText},
     * once, while {@code l} lives; {@code l} itself when it is not over one.
     *
     * <p>A layout over a {@code PrecomputedText} draws right and breaks its
     * lines right, but asked for a position inside a styled run (every
     * character of a text whose whole content is one run) Android 15 answers
     * the run's far edge: {@code getPrimaryHorizontal} of the 5th character
     * of a line is the line's end, {@code getOffsetForHorizontal} anywhere
     * on it its start or end, and {@code getSelectionPath} of a word the
     * whole line. A long press then selected from the word to the line's
     * end, the highlight and the handles landed elsewhere, and a tap could
     * miss its link. Positions at span boundaries (backgrounds, underlines)
     * are right, so drawing keeps the measured layout.
     *
     * <p>Android 8 has no {@code PrecomputedText} ({@link #prepare} does not
     * make one there): naming the class throws {@code NoClassDefFoundError},
     * so the level is checked first.
     */
    static Layout geometry(Layout l) {
        if (l == null || android.os.Build.VERSION.SDK_INT < 28 || !(l.getText() instanceof PrecomputedText)) return l;
        Spanned text = (Spanned) l.getText();
        Owner[] owner = text.getSpans(0, text.length(), Owner.class);
        return owner.length == 0 || owner[0].prepared == null ? l : owner[0].prepared.geometry(l);
    }

    /**
     * The layout to draw a final layout {@code l} with, and to ask where what is drawn with its glyphs goes
     * (backgrounds, underlines, attachments). From Android 15 on, a layout over plain spans puts a line's first glyph
     * at the line's start; one over a {@code PrecomputedText} still puts half the letter spacing before it. Text with
     * letter spacing is drawn from {@link SameLines} there. Justified text is not: that would lay it out again.
     */
    static Layout drawLayout(Layout l) {
        if (l == null || android.os.Build.VERSION.SDK_INT < 35 || !(l.getText() instanceof PrecomputedText)) return l;
        Spanned text = (Spanned) l.getText();
        Owner[] owner = text.getSpans(0, text.length(), Owner.class);
        return owner.length > 0 && owner[0].prepared != null && owner[0].prepared.drawnBySameLines ? geometry(l) : l;
    }

    static Object prepare(String text, int[] ints, float[] floats, String[] strings, int align,
                          int maxLines, int ellipsize, float density, float indent, int shadowColor,
                          float shadowDx, float shadowDy, float shadowRadius, float[] attachments,
                          String strutFamily, int strutWeight, boolean strutItalic, float strutSize,
                          float strutLineHeight) {
        // A text without a limit of one line may fit on one, but its box is not known yet: where it does not fit, its runs
        // would be prepared after all, on the engine thread alone and not on the text workers.
        if (maxLines != 1 || ellipsize != 0 || !cuts(text) || !plain(text, ints, floats, align, indent, attachments)) {
            return prepareRuns(text, ints, floats, strings, align, maxLines, ellipsize, density, indent, shadowColor,
                    shadowDx, shadowDy, shadowRadius, attachments, strutFamily, strutWeight, strutItalic, strutSize,
                    strutLineHeight);
        }
        TextPaint paint = paint(density, shadowColor, shadowDx, shadowDy, shadowRadius);
        int sizePx = Math.round(floats[0] * density);
        Typeface face = typeface(ints[6] >= 0 ? strings[ints[6]] : null, ints[2], (ints[3] & ITALIC) != 0);
        paint.setTextSize(sizePx);
        paint.setTypeface(face);
        paint.setFontFeatureSettings(ints[7] >= 0 ? strings[ints[7]] : null);
        paint.setColor(ints[4]);
        // The line's height as `prepareRuns`' spans choose it, in their order.
        Paint.FontMetricsInt line = paint.getFontMetricsInt();
        int ascent = line.ascent, descent = line.descent;
        if (floats[1] > 0) new ExactLineHeight(floats[1] * density).chooseHeight(text, 0, text.length(), 0, 0, line);
        float strutHeight = strutLineHeight * density;
        if (strutHeight > 0) {
            int strutPx = Math.round(strutSize * density);
            Typeface strutFace = typeface(strutFamily, strutWeight, strutItalic);
            // The paragraph's own font, mostly.
            if (strutFace != face || strutPx != sizePx) {
                TextPaint measure = new TextPaint();
                measure.setTypeface(strutFace);
                measure.setTextSize(strutPx);
                Paint.FontMetricsInt font = measure.getFontMetricsInt();
                ascent = font.ascent;
                descent = font.descent;
            }
            new Strut(ascent, descent, strutHeight, strutPx, 1, new int[] {0}, new int[] {text.length()},
                    new int[] {sizePx}).chooseHeight(text, 0, text.length(), 0, 0, line);
        }
        int aligned = align & 15;
        return new Plain(text, paint, floats[0] * density, aligned == ALIGN_CENTER ? Layout.Alignment.ALIGN_CENTER
                : aligned == ALIGN_RIGHT ? Layout.Alignment.ALIGN_OPPOSITE : Layout.Alignment.ALIGN_NORMAL,
                line.descent - line.ascent, line.descent, Math.max(0, strutHeight), density);
    }

    /** The most characters of a text a plain line cuts itself: each one's advance is kept for it. */
    private static final int CUT_LENGTH = 64;

    /**
     * Whether {@link Plain#cut} can cut a text of one line with an end ellipsis. Left to {@code StaticLayout}: a text
     * that ends in whitespace, which it lets stick out of the line, and one with a soft hyphen, where it may break.
     */
    private static boolean cuts(String text) {
        int length = text.length();
        return length > 0 && length <= CUT_LENGTH && !isSpace(text.charAt(length - 1)) && text.indexOf('\u00ad') < 0;
    }

    /** Whitespace, a no-break space too. */
    private static boolean isSpace(char c) {
        return Character.isWhitespace(c) || Character.isSpaceChar(c);
    }

    /**
     * Whether a text on one line that is cut at its end ({@link #cuts}) can be a {@link PlainLine}: one run of a style
     * a paint holds, left to right without looking (Android's own test, {@code TextUtils.couldAffectRtl}, which takes
     * surrogates for right to left), and nothing that breaks or moves its line.
     */
    private static boolean plain(String text, int[] ints, float[] floats, int align, float indent,
                                 float[] attachments) {
        int length = text.length();
        if (ints.length != SPAN_INTS || ints[0] != 0 || ints[1] < length) return false;
        // Spans draw decorations, a background, hidden text, variable font axes, letter spacing and a baseline shift.
        // Italic is the typeface's.
        if ((ints[3] & ~ITALIC) != 0 || ints[11] >= 0 || floats[2] != 0 || floats[8] != 0) return false;
        // An indent, attachments, a direction from right to left and `justify` take a layout with line breaking.
        if (indent > 0 || attachments.length > 0 || (align >> 4) > 1 || (align & 15) == ALIGN_JUSTIFY) return false;
        for (int i = 0; i < length; i++) {
            char c = text.charAt(i);
            if (c < ' ' || c == 0x85 || (c >= 0x0590 && c <= 0x08ff) || (c >= 0x200b && c <= 0x200f)
                    || (c >= 0x2028 && c <= 0x202e) || (c >= 0x2060 && c <= 0x206f) || (c >= 0xd800 && c <= 0xdfff)
                    || (c >= 0xfb1d && c <= 0xfdff) || c >= 0xfe70) {
                // Fullwidth forms are left to right.
                if (c < 0xff00 || c > 0xffef) return false;
            }
        }
        return true;
    }

    private static TextPaint paint(float density, int shadowColor, float shadowDx, float shadowDy,
                                   float shadowRadius) {
        TextPaint paint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
        paint.density = density;
        if ((shadowColor >>> 24) != 0) {
            // A zero radius would remove the shadow layer.
            paint.setShadowLayer(Math.max(0.01f, shadowRadius * density), shadowDx * density, shadowDy * density, shadowColor);
        }
        return paint;
    }

    /**
     * A line of text in one style, which its paint holds: no spans, no {@code PrecomputedText} and no line breaking.
     * {@code Layout} places the line by its width and draws it with one {@code Canvas.drawText}.
     */
    static final class PlainLine extends Layout {
        /** The directions of a line all left to right, by which {@code Layout} draws it without looking for runs. */
        static final Directions LEFT_TO_RIGHT =
                StaticLayout.Builder.obtain("a", 0, 1, new TextPaint(), 100).build().getLineDirections(0);

        /** The font size asked for, in pixels: the paint's is whole, as {@link FontSpan} draws ({@link #lines}). */
        final float fontSize;
        private final int height, descent;
        /** Where its ellipsis is, up to the text's end; the text's length when it has none. */
        private final int ellipsisStart;
        private PlainLine opaque;

        PlainLine(CharSequence text, TextPaint paint, float fontSize, int width, Alignment alignment, int height,
                  int descent, int ellipsisStart) {
            super(text, paint, width, alignment, 1, 0);
            this.fontSize = fontSize;
            this.height = height;
            this.descent = descent;
            this.ellipsisStart = ellipsisStart;
        }

        /** With {@link #drawCoverage}'s paint. */
        PlainLine opaque() {
            if (opaque == null) {
                TextPaint paint = new TextPaint();
                paint.set(getPaint());
                paint.setColor(0xff000000);
                paint.clearShadowLayer();
                opaque = new PlainLine(getText(), paint, fontSize, getWidth(), getAlignment(), height, descent,
                        ellipsisStart);
            }
            return opaque;
        }

        @Override public int getLineCount() { return 1; }
        @Override public int getLineTop(int line) { return line == 0 ? 0 : height; }
        @Override public int getLineDescent(int line) { return descent; }
        @Override public int getLineStart(int line) { return line == 0 ? 0 : getText().length(); }
        @Override public int getParagraphDirection(int line) { return DIR_LEFT_TO_RIGHT; }
        @Override public boolean getLineContainsTab(int line) { return false; }
        @Override public Directions getLineDirections(int line) { return LEFT_TO_RIGHT; }
        @Override public int getTopPadding() { return 0; }
        @Override public int getBottomPadding() { return 0; }
        @Override public int getEllipsisStart(int line) { return ellipsisStart < getText().length() ? ellipsisStart : 0; }
        @Override public int getEllipsisCount(int line) { return getText().length() - ellipsisStart; }
    }

    /** A prepared text that is a {@link PlainLine}, cut at its end where it does not fit. */
    private static final class Plain {
        private final String text;
        private final TextPaint paint;
        private final float fontSize;
        private final Layout.Alignment alignment;
        private final int height, descent;
        final float density;
        /** The line's width in pixels, and its {@link #measure}. */
        final int natural;
        final long size;
        private final float lineHeightPx;
        /** The advance of each character, for {@link #cut}. */
        private final float[] advances;
        private PlainLine line;
        /** Its ellipsis's advance, once it is cut. */
        private float ellipsis = Float.NaN;
        /** The last lines {@link #cut} made, each in a box of its width: as many as {@link Prepared} keeps layouts. */
        private PlainLine[] cutLines;
        /** Their {@link #measure}, taken before the UI thread has them: measuring a {@code Layout} writes to it. */
        private long[] cutSizes;
        private int nextCut;

        Plain(String text, TextPaint paint, float fontSize, Layout.Alignment alignment, int height, int descent,
              float lineHeightPx, float density) {
            this.text = text;
            this.paint = paint;
            this.fontSize = fontSize;
            this.alignment = alignment;
            this.height = height;
            this.descent = descent;
            this.lineHeightPx = lineHeightPx;
            this.density = density;
            // What it is cut by. Its width is their sum, so that one number says whether it fits and where it is cut.
            advances = new float[text.length()];
            paint.getTextWidths(text, advances);
            float total = 0;
            for (float advance : advances) total += advance;
            natural = (int) Math.ceil(total);
            size = size(natural, height, 1, lineHeightPx, density);
        }

        /** Its line in a box at least {@link #natural} wide. */
        PlainLine line(int widthPx) {
            // At the left it draws the same in any.
            int width = alignment == Layout.Alignment.ALIGN_NORMAL ? natural : widthPx;
            if (line == null || line.getWidth() != width) {
                line = new PlainLine(text, paint, fontSize, width, alignment, height, descent, text.length());
            }
            return line;
        }

        /** Where {@link #cutLines} has its line in a box less than {@link #natural} wide. It makes that array. */
        private int cut(int box) {
            if (cutLines == null) {
                cutLines = new PlainLine[4];
                cutSizes = new long[4];
            }
            for (int i = 0; i < cutLines.length; i++) if (cutLines[i] != null && cutLines[i].getWidth() == box) return i;
            int slot = nextCut;
            nextCut = (nextCut + 1) % cutLines.length;
            PlainLine line = cutLine(box);
            cutLines[slot] = line;
            cutSizes[slot] = size((int) Math.ceil(Math.min(line.getLineWidth(0), box)), height, 1, lineHeightPx, density);
            return slot;
        }

        /** Cuts where {@code StaticLayout} does ({@code calculateEllipsis}) and {@link Prepared#build} moves the cut to. */
        private PlainLine cutLine(int box) {
            if (Float.isNaN(ellipsis)) {
                // Measuring changes a paint for a moment, and the UI thread may be drawing with this one. The ellipsis
                // is measured in the size asked for, and drawn in the whole one.
                TextPaint measure = new TextPaint(paint);
                measure.setTextSize(fontSize);
                ellipsis = measure.measureText("\u2026");
            }
            int length = text.length(), at = 0;
            float sum = 0;
            while (at < length && advances[at] + sum + ellipsis <= box) sum += advances[at++];
            while (at > 0 && isSpace(text.charAt(at - 1))) at--;
            // As `Layout` hands out a cut text: as long as it was.
            char[] shown = text.toCharArray();
            shown[at] = '\u2026';
            java.util.Arrays.fill(shown, at + 1, length, '\ufeff');
            return new PlainLine(new String(shown), paint, fontSize, box, alignment, height, descent, at);
        }
    }

    /** {@link #prepare} for any text: its runs as spans, measured for the line breaks of every width. */
    static Prepared prepareRuns(String text, int[] ints, float[] floats, String[] strings, int align,
                                int maxLines, int ellipsize, float density, float indent, int shadowColor,
                                float shadowDx, float shadowDy, float shadowRadius, float[] attachments,
                                String strutFamily, int strutWeight, boolean strutItalic, float strutSize,
                                float strutLineHeight) {
        boolean joined = joinsWords(text, attachments);
        // A few spans are searched as fast as they are kept.
        int spans = ints.length / SPAN_INTS, room = spans <= 4 ? 0 : spans * 3 + attachments.length / 6 + 4;
        Spannable s = joined ? new JoinedText(new SpannableString(text), room) : new SpannableString(text);
        TextPaint paint = paint(density, shadowColor, shadowDx, shadowDy, shadowRadius);
        // The span background being extended over neighboring runs.
        Background background = null;
        int backgroundStart = 0, backgroundEnd = 0;
        // The line height being extended over neighboring runs: `StaticLayout` asks each span of a paragraph on each
        // of its lines, whether or not the span is on it.
        ExactLineHeight exact = null;
        int exactStart = 0, exactEnd = 0;
        android.graphics.Paint.FontMetrics metrics = new android.graphics.Paint.FontMetrics();
        TextPaint measure = new TextPaint();
        // Each run's range and pixel size, for `Strut`.
        int[] runStarts = new int[spans], runEnds = new int[spans], runSizes = new int[spans];
        int runs = 0;
        // The strut's typeface, where a run has it (mostly): finding one builds its key.
        Typeface strutFace = null;
        for (int i = 0; i < spans; i++) {
            int o = i * SPAN_INTS;
            int start = ints[o], end = Math.min(ints[o + 1], text.length());
            if (start >= end) continue;
            int weight = ints[o + 2], flags = ints[o + 3], color = ints[o + 4];
            String family = ints[o + 6] >= 0 ? strings[ints[o + 6]] : null;
            String features = ints[o + 7] >= 0 ? strings[ints[o + 7]] : null;
            String axes = ints[o + 11] >= 0 ? strings[ints[o + 11]] : null;
            float size = floats[i * SPAN_FLOATS] * density;
            float lineHeight = floats[i * SPAN_FLOATS + 1] * density;
            float spacing = floats[i * SPAN_FLOATS + 2] * density;
            float thickness = floats[i * SPAN_FLOATS + 3] * density;
            float offset = floats[i * SPAN_FLOATS + 4] * density;
            // `verticalAlign` on the spans it is in: its baseline raised by it (negative: lowered).
            int shift = Math.round(floats[i * SPAN_FLOATS + 8] * density);
            Typeface typeface = typeface(family, weight, (flags & ITALIC) != 0, axes);
            if (strutFace == null && axes == null && weight == strutWeight && (flags & ITALIC) != 0 == strutItalic
                    && java.util.Objects.equals(family, strutFamily)) {
                strutFace = typeface;
            }
            if (i == 0) {
                // Base metrics (empty lines, ellipsis) follow the first run.
                paint.setTextSize(size);
                paint.setTypeface(typeface);
                paint.setFontFeatureSettings(features);
                paint.setFontVariationSettings(paintAxes(weight, axes));
            }
            int f = Spanned.SPAN_EXCLUSIVE_EXCLUSIVE;
            s.setSpan(new RunColor(color), start, end, f);
            s.setSpan(new FontSpan(Math.round(size), typeface, spacing, features, paintAxes(weight, axes)), start, end, f);
            if (lineHeight > 0) {
                if (exact == null || exact.height != lineHeight || exactEnd != start) {
                    if (exact != null) s.setSpan(exact, exactStart, exactEnd, Spanned.SPAN_INCLUSIVE_INCLUSIVE);
                    exact = new ExactLineHeight(lineHeight);
                    exactStart = start;
                }
                exactEnd = end;
            }
            runStarts[runs] = start;
            runEnds[runs] = end;
            runSizes[runs] = Math.round(size);
            runs++;
            // StaticLayout does not draw decorations of precomputed text:
            // TextBox draws these.
            if ((flags & (UNDERLINE | STRIKE)) != 0) {
                s.setSpan(new Decoration((flags & UNDERLINE) != 0, (flags & STRIKE) != 0, ints[o + 5], size,
                        ints[o + 8], thickness, offset, shift), start, end, f);
            }
            if ((flags & HIDDEN) != 0) s.setSpan(new Hidden(), start, end, f);
            if ((flags & BACKGROUND) != 0) {
                measure.setTypeface(typeface);
                measure.setTextSize(size);
                measure.getFontMetrics(metrics);
                // A shifted run's box goes with its glyphs.
                metrics.ascent -= shift;
                metrics.descent -= shift;
                float radius = floats[i * SPAN_FLOATS + 5] * density;
                float top = floats[i * SPAN_FLOATS + 6] * density;
                float bottom = floats[i * SPAN_FLOATS + 7] * density;
                if (background != null && background.same(ints[o + 9], ints[o + 10], radius, top, bottom) && backgroundEnd == start) {
                    background.ascentPx = Math.max(background.ascentPx, -metrics.ascent);
                    background.descentPx = Math.max(background.descentPx, metrics.descent);
                } else {
                    if (background != null) s.setSpan(background, backgroundStart, backgroundEnd, f);
                    background = new Background(ints[o + 9], ints[o + 10], radius, top, bottom, -metrics.ascent, metrics.descent);
                    backgroundStart = start;
                }
                backgroundEnd = end;
            }
        }
        if (exact != null) s.setSpan(exact, exactStart, exactEnd, Spanned.SPAN_INCLUSIVE_INCLUSIVE);
        if (background != null) s.setSpan(background, backgroundStart, backgroundEnd, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        // Shifted runs, after every other line height span (the strut's
        // too, below): each grows the lines it is on to hold it.
        java.util.ArrayList<Object[]> shifts = new java.util.ArrayList<>();
        for (int i = 0; i < spans; i++) {
            int o = i * SPAN_INTS;
            int start = ints[o], end = Math.min(ints[o + 1], text.length());
            int shift = Math.round(floats[i * SPAN_FLOATS + 8] * density);
            if (start >= end || shift == 0) continue;
            measure.setTypeface(typeface(ints[o + 6] >= 0 ? strings[ints[o + 6]] : null, ints[o + 2],
                    (ints[o + 3] & ITALIC) != 0, ints[o + 11] >= 0 ? strings[ints[o + 11]] : null));
            measure.setTextSize(Math.round(floats[i * SPAN_FLOATS] * density));
            Paint.FontMetricsInt font = measure.getFontMetricsInt();
            shifts.add(new Object[] {new Shift(shift, font.ascent, font.descent), start, end});
        }
        float strutHeight = strutLineHeight * density;
        if (strutHeight > 0 && text.length() > 0) {
            // After the runs' line heights: it chooses last.
            int strutPx = Math.round(strutSize * density);
            measure.setTypeface(strutFace != null ? strutFace : typeface(strutFamily, strutWeight, strutItalic));
            measure.setTextSize(strutPx);
            Paint.FontMetricsInt font = measure.getFontMetricsInt();
            s.setSpan(new Strut(font.ascent, font.descent, strutHeight, strutPx, runs, runStarts, runEnds, runSizes),
                    0, text.length(), Spanned.SPAN_INCLUSIVE_INCLUSIVE);
        }
        for (Object[] shift : shifts) {
            s.setSpan(shift[0], (int) shift[1], (int) shift[2], Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        // Attachments (offset, width, height in dp, vertical alignment, how
        // far below its top its own baseline is in dp or a negative number,
        // how far the baseline it stands on is raised in dp): placeholders
        // of their size, placed in their line.
        for (int i = 0; i + 5 < attachments.length; i += 6) {
            int at = (int) attachments[i];
            if (at < 0 || at >= text.length()) continue;
            float baseline = attachments[i + 4];
            s.setSpan(new Attachment(Math.round(attachments[i + 1] * density), Math.round(attachments[i + 2] * density),
                    (int) attachments[i + 3], baseline < 0 ? -1 : Math.round(baseline * density),
                    Math.round(attachments[i + 5] * density)), at, at + 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        // `encode` packs the writing direction and the layout direction in.
        int writing = (align >> 4) & 3;
        boolean rtlLayout = (align & 0x100) != 0;
        align &= 15;
        TextDirectionHeuristic direction = writing == 1 ? TextDirectionHeuristics.LTR
                : writing == 2 ? TextDirectionHeuristics.RTL
                : rtlLayout ? TextDirectionHeuristics.FIRSTSTRONG_RTL : TextDirectionHeuristics.FIRSTSTRONG_LTR;
        // `auto` is the right side right to left (as on iOS).
        if (align == ALIGN_AUTO && rtlLayout) align = ALIGN_RIGHT;
        Layout.Alignment alignment = align == ALIGN_CENTER ? Layout.Alignment.ALIGN_CENTER : Layout.Alignment.ALIGN_NORMAL;
        boolean endAligned = false;
        if (align == ALIGN_LEFT || align == ALIGN_RIGHT) {
            // Left and right are absolute, while Android's alignments follow
            // each paragraph's direction: align each paragraph by its own.
            int start = 0;
            while (start <= text.length()) {
                int end = text.indexOf('\n', start);
                if (end < 0) end = text.length();
                boolean rtl = direction.isRtl(text, start, end - start);
                boolean normal = (align == ALIGN_LEFT) != rtl;
                endAligned |= !normal;
                int spanEnd = Math.min(end + 1, text.length());
                if (spanEnd > start) {
                    s.setSpan(new AlignmentSpan.Standard(normal ? Layout.Alignment.ALIGN_NORMAL : Layout.Alignment.ALIGN_OPPOSITE),
                            start, spanEnd, Spanned.SPAN_PARAGRAPH);
                }
                start = end + 1;
            }
        }
        // CSS `text-indent`: a leading margin on the first line of each
        // paragraph only, from its leading edge, which line breaking takes
        // the width of too.
        int margin = Math.round(Math.max(0.0f, indent) * density);
        if (margin > 0) {
            int start = 0;
            while (start < text.length()) {
                int end = text.indexOf('\n', start);
                int spanEnd = Math.min((end < 0 ? text.length() : end) + 1, text.length());
                s.setSpan(new LeadingMarginSpan.Standard(margin, 0), start, spanEnd,
                        Spanned.SPAN_PARAGRAPH);
                if (end < 0) break;
                start = end + 1;
            }
        }
        TextUtils.TruncateAt truncate;
        switch (ellipsize) {
            case 1: truncate = TextUtils.TruncateAt.START; break;
            case 2: truncate = TextUtils.TruncateAt.MIDDLE; break;
            case 3: truncate = null; break;
            default: truncate = TextUtils.TruncateAt.END;
        }
        // Glyphs are measured once here; every layout width reuses them.
        // Android 8 has no PrecomputedText: each layout measures the spans
        // again, with the same breaks (the core caches layouts per width).
        CharSequence measured = s;
        Owner owner = null;
        // `geometry` and `shownLines` reach this text's `Prepared` through its spans.
        if (s.length() > 0) {
            owner = new Owner();
            s.setSpan(owner, 0, s.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        if (android.os.Build.VERSION.SDK_INT >= 28) {
            PrecomputedText.Params params = new PrecomputedText.Params.Builder(paint)
                    .setBreakStrategy(LineBreaker.BREAK_STRATEGY_SIMPLE)
                    .setHyphenationFrequency(Layout.HYPHENATION_FREQUENCY_NONE)
                    .setTextDirection(direction)
                    .build();
            measured = PrecomputedText.create(s, params);
            if (joined) ((JoinedText) s).copied();
        }
        Prepared prepared = new Prepared(measured, paint, alignment, align == ALIGN_JUSTIFY, endAligned, maxLines,
                truncate, density, margin, direction, joined);
        if (owner != null) owner.prepared = prepared;
        if (text.length() > 0) prepared.lineHeightPx = Math.max(0, strutLineHeight * density);
        return prepared;
    }

    /**
     * Whether padding in {@code text} joins the letters beside it: its attachment stands on U+2060 then
     * (`AttributedText::join_padding` in nsh-core). Not on Android 8, which has no {@code PrecomputedText}.
     */
    private static boolean joinsWords(String text, float[] attachments) {
        if (android.os.Build.VERSION.SDK_INT < 28) return false;
        for (int i = 0; i + 5 < attachments.length; i += 6) {
            int at = (int) attachments[i];
            if (at >= 0 && at < text.length() && text.charAt(at) == '\u2060') return true;
        }
        return false;
    }

    /**
     * Spans to break lines over where padding stands inside a word. Android writes U+FFFC over every
     * {@code ReplacementSpan} it finds before it looks for breaks ({@code MeasuredParagraph}), and a line may break on
     * either side of that character. Asked for that class alone, this leaves out the attachments on U+2060, so the
     * joiner stays and holds the word together. They are still measured and drawn: those ask for
     * {@code MetricAffectingSpan}. Were an Android version to ask in another way, lines would break around the padding
     * as around any attachment.
     */
    private static final class JoinedText implements Spannable, android.text.GetChars {
        private final SpannableString text;
        /**
         * The spans set here with their start, end and flags, until {@link #copied}. {@code PrecomputedText} copies
         * them by asking for each of these in turn, which {@code SpannableString} answers by a search through all.
         * Null: not kept.
         */
        private Object[] spans;
        private int[] places;
        private int count;
        /** Where {@link #find} found the last one. */
        private int last;

        /** {@code room}: how many spans to expect, or 0 to keep none. */
        JoinedText(SpannableString text, int room) {
            this.text = text;
            if (room > 0) {
                spans = new Object[room];
                places = new int[room * 3];
            }
        }

        /** The text is measured: only {@link #text} is needed from here on. */
        void copied() {
            spans = null;
            places = null;
            count = 0;
        }

        @Override
        public void setSpan(Object span, int start, int end, int flags) {
            text.setSpan(span, start, end, flags);
            if (spans == null) return;
            if (count == spans.length) {
                spans = java.util.Arrays.copyOf(spans, count * 2);
                places = java.util.Arrays.copyOf(places, count * 6);
            }
            spans[count] = span;
            places[count * 3] = start;
            places[count * 3 + 1] = end;
            places[count * 3 + 2] = flags;
            count++;
        }

        @Override
        public void removeSpan(Object span) {
            throw new UnsupportedOperationException();
        }

        /** The index of {@code span} in {@link #spans}, from the last one found on, or -1. */
        private int find(Object span) {
            for (int i = last; i < count; i++) if (spans[i] == span) return last = i;
            for (int i = 0; i < last && i < count; i++) if (spans[i] == span) return last = i;
            return -1;
        }

        @Override
        public <T> T[] getSpans(int start, int end, Class<T> type) {
            T[] found = text.getSpans(start, end, type);
            if ((Class<?>) type != android.text.style.ReplacementSpan.class) return found;
            int kept = 0;
            for (T span : found) if (text.charAt(getSpanStart(span)) != '\u2060') found[kept++] = span;
            return kept == found.length ? found : java.util.Arrays.copyOf(found, kept);
        }

        @Override
        public int getSpanStart(Object span) {
            int i = find(span);
            return i < 0 ? text.getSpanStart(span) : places[i * 3];
        }

        @Override
        public int getSpanEnd(Object span) {
            int i = find(span);
            return i < 0 ? text.getSpanEnd(span) : places[i * 3 + 1];
        }

        @Override
        public int getSpanFlags(Object span) {
            int i = find(span);
            return i < 0 ? text.getSpanFlags(span) : places[i * 3 + 2];
        }

        @Override
        public int nextSpanTransition(int start, int limit, Class type) {
            return text.nextSpanTransition(start, limit, type);
        }

        @Override
        public void getChars(int start, int end, char[] out, int at) {
            text.getChars(start, end, out, at);
        }

        @Override
        public int length() {
            return text.length();
        }

        @Override
        public char charAt(int index) {
            return text.charAt(index);
        }

        @Override
        public CharSequence subSequence(int start, int end) {
            return text.subSequence(start, end);
        }

        @Override
        public String toString() {
            return text.toString();
        }
    }

    /**
     * A width in dp to whole pixels, down ({@code up} false) or up. Layout
     * lands widths on device pixels (a text measured 64 pixels is 64 / 2.625
     * dp), but a width that went through the layout's arithmetic (a box's
     * width less its padding) comes back a hair off: 63.99999 pixels, which
     * floored is a pixel narrower than the text and breaks its last word onto
     * a line of its own. Within a thousandth of a pixel is that pixel.
     */
    private static int toPixels(float dp, float density, boolean up) {
        float px = dp * density;
        int nearest = Math.round(px);
        if (Math.abs(px - nearest) < 1e-3f) return nearest;
        return (int) (up ? Math.ceil(px) : Math.floor(px));
    }

    /** Size in dp, packed as two float bit patterns (width high). */
    static long measure(Object prepared, float maxWidthDp) {
        if (prepared instanceof Plain) {
            Plain plain = (Plain) prepared;
            int width = Float.isNaN(maxWidthDp) ? plain.natural : Math.max(0, toPixels(maxWidthDp, plain.density, false));
            if (width >= plain.natural) return plain.size;
            int cut = plain.cut(width);
            return plain.cutSizes[cut];
        }
        Prepared p = (Prepared) prepared;
        int width = p.desired();
        if (!Float.isNaN(maxWidthDp)) {
            // Text that fits lays out as at its natural width: same layout.
            width = Math.min(width, toPixels(maxWidthDp, p.density, false));
        }
        // An ellipsis after a hard-broken line has no room at the natural
        // width: only then lay out again, in all the width there is.
        if (width == p.desired() && ellipsizesNatural(p, p.layout(width))) {
            width = Float.isNaN(maxWidthDp)
                    ? width + (int) Math.ceil(p.paint.measureText("\u2026")) + 1
                    : toPixels(maxWidthDp, p.density, false);
        }
        for (int i = 0; i < p.measuredWidths.length; i++) {
            if (p.measuredWidths[i] == width) return p.measuredSizes[i];
        }
        long size = measureAt(p, width);
        p.measuredWidths[p.nextMeasured] = width;
        p.measuredSizes[p.nextMeasured] = size;
        p.nextMeasured = (p.nextMeasured + 1) % p.measuredWidths.length;
        return size;
    }

    private static long measureAt(Prepared p, int width) {
        StaticLayout layout = p.layout(width);
        // Without an ellipsis StaticLayout ignores maxLines: count the lines
        // here (the view clips the rest).
        int lines = layout.getLineCount();
        if (p.maxLines > 0) lines = Math.min(lines, p.maxLines);
        float max = 0;
        for (int i = 0; i < lines; i++) max = Math.max(max, p.lineWidth(layout, i));
        // The negative letter spacing `desired()` adds back is not in the
        // lines' widths: without it the box is too narrow for the line, and
        // the final layout breaks it.
        int w = Math.min(p.wholeWidth(max), width);
        return size(w, layout.getLineTop(lines), lines, p.lineHeightPx, p.density);
    }

    /** The size in dp of {@code lines} lines {@code widthPx} by {@code top} pixels, packed as {@link #measure}. */
    private static long size(int widthPx, int top, int lines, float lineHeightPx, float density) {
        float w = widthPx / density;
        // Lines all on the line height's grid (`linePixels`): the exact
        // height, as a view of `lines` times the line height, which the
        // layout lands on device pixels the same way.
        float h = (lineHeightPx >= 1 && lines > 0 && top == Math.round(lines * lineHeightPx)
                ? lines * lineHeightPx : top) / density;
        return ((long) Float.floatToRawIntBits(w) << 32) | (Float.floatToRawIntBits(h) & 0xffffffffL);
    }

    /** The final layout, in px, for a box of the given dp size. */
    static Object layout(Object prepared, float widthDp, float heightDp) {
        if (prepared instanceof Plain) {
            Plain plain = (Plain) prepared;
            int width = Math.max(0, toPixels(widthDp, plain.density, true));
            if (width >= plain.natural) return plain.line(width);
            int cut = plain.cut(width);
            return plain.cutLines[cut];
        }
        Prepared p = (Prepared) prepared;
        int width = toPixels(widthDp, p.density, true);
        // Left-aligned LTR text that fits draws the same in a wider box: keep
        // its natural layout, unless it ellipsizes there (an ellipsis on a
        // hard-broken line then needs the wider box's room, not its own width).
        if (p.alignment == Layout.Alignment.ALIGN_NORMAL && !p.justify && !p.endAligned
                && width >= p.desired()) {
            StaticLayout natural = p.layout(p.desired());
            if (natural.getParagraphDirection(0) == Layout.DIR_LEFT_TO_RIGHT && !ellipsizesNatural(p, natural)) {
                return natural;
            }
        }
        return p.layout(width);
    }

    /** Whether {@code l}, laid out at its natural width, has an ellipsis: there is no room for one beside its line. */
    private static boolean ellipsizesNatural(Prepared p, StaticLayout l) {
        if (p.maxLines <= 0 || p.ellipsize == null) return false;
        for (int i = 0; i < l.getLineCount(); i++) if (l.getEllipsisCount(i) > 0) return true;
        return false;
    }

    /** Floats per line of {@link #lines}. */
    static final int LINE_FLOATS = 10;

    /**
     * The lines of a final layout (`onTextLayout`), in dp: start and end
     * offsets (UTF-16), left, top, width, height, ascent, descent, cap
     * height and x height, per line.
     */
    static float[] lines(Object layout, float density) {
        if (!(layout instanceof Layout)) return new float[0];
        Layout l = (Layout) layout;
        int count = shownLines(l);
        float[] out = new float[count * LINE_FLOATS];
        android.graphics.Rect bounds = new android.graphics.Rect();
        TextPaint paint = new TextPaint(l.getPaint());
        if (l instanceof PlainLine) paint.setTextSize(((PlainLine) l).fontSize);
        paint.getTextBounds("H", 0, 1, bounds);
        float cap = bounds.height();
        paint.getTextBounds("x", 0, 1, bounds);
        float x = bounds.height();
        for (int i = 0; i < count; i++) {
            int o = i * LINE_FLOATS;
            out[o] = l.getLineStart(i);
            out[o + 1] = l.getLineEnd(i);
            out[o + 2] = l.getLineLeft(i) / density;
            out[o + 3] = l.getLineTop(i) / density;
            out[o + 4] = l.getLineWidth(i) / density;
            out[o + 5] = (l.getLineBottom(i) - l.getLineTop(i)) / density;
            out[o + 6] = -l.getLineAscent(i) / density;
            out[o + 7] = l.getLineDescent(i) / density;
            out[o + 8] = cap / density;
            out[o + 9] = x / density;
        }
        return out;
    }

    /**
     * Where a final layout put its attachments, in text order: x, y (top
     * left, dp) each, NaN for ones cut off (lines past the limit, an
     * ellipsis).
     */
    static float[] attachments(Object layout, float density) {
        if (!(layout instanceof Layout)) return new float[0];
        Layout l = drawLayout((Layout) layout);
        CharSequence text = l.getText();
        if (!(text instanceof Spanned)) return new float[0];
        Spanned spanned = (Spanned) text;
        Attachment[] spans = spanned.getSpans(0, text.length(), Attachment.class);
        java.util.Arrays.sort(spans, (a, b) -> spanned.getSpanStart(a) - spanned.getSpanStart(b));
        float[] out = new float[spans.length * 2];
        int lines = shownLines(l);
        for (int i = 0; i < spans.length; i++) {
            Attachment a = spans[i];
            int at = spanned.getSpanStart(a);
            int line = l.getLineForOffset(at);
            boolean shown = lines > 0 && at < l.getLineEnd(lines - 1);
            if (shown && l.getEllipsisCount(line) > 0) shown = at < l.getLineStart(line) + l.getEllipsisStart(line);
            if (!shown) {
                out[i * 2] = Float.NaN;
                out[i * 2 + 1] = Float.NaN;
                continue;
            }
            float x = l.getPrimaryHorizontal(at);
            // Right to left, the placeholder extends left of its offset.
            if (l.isRtlCharAt(at)) x -= a.width;
            out[i * 2] = x / density;
            out[i * 2 + 1] = (l.getLineBaseline(line) - a.ascent) / density;
        }
        return out;
    }

    // Hit testing of a final layout: the caret at a point, a caret's box and the
    // boxes of a range (`TextEngine::hit_test`, `caret_rect` and `range_rects`).
    // The engine thread asks through JNI in dp; the UI thread (TextBox,
    // SelectableView, TestAgent) asks the same methods in px (`density` 1), so one
    // implementation answers both. Coordinates are the layout's own, which is the
    // content box: the layouts are made without padding and TextBox draws them
    // translated to the box's corner.

    /** A hit: the offset in the low 32 bits, bit 32 for a caret at the end of a wrapped line. */
    private static long packHit(int offset, boolean upstream) {
        return (upstream ? 1L << 32 : 0L) | (offset & 0xffffffffL);
    }

    /** The offset (UTF-16) of a {@link #hitTest} result. */
    static int hitOffset(long hit) {
        return (int) hit;
    }

    /**
     * Whether a {@link #hitTest} result is the end of a wrapped line, on that
     * line (`Affinity::Upstream`): its offset is the next line's start too.
     */
    static boolean hitUpstream(long hit) {
        return (hit >>> 32) != 0;
    }

    /**
     * The caret nearest ({@code x}, {@code y}) of a final layout, as {@link
     * #hitOffset} and {@link #hitUpstream} read it: on the line at that height
     * (the first above the text, the last below it), at the caret edge nearest x
     * (bidirectional text in visual order). A point past the end of a wrapped
     * line gives its end, upstream; a line that ends in a break character stops
     * before it. {@code density}: px per unit of {@code x} and {@code y}.
     */
    static long hitTest(Object layout, float x, float y, float density) {
        if (!(layout instanceof Layout)) return 0;
        Layout l = geometry((Layout) layout);
        int lines = l.getLineCount();
        if (lines == 0) return 0;
        x *= density;
        y *= density;
        int line = Math.min(l.getLineForVertical((int) y), Math.max(0, shownLines(l) - 1));
        // Android's nearest caret. On a line that is not the text's last it stops
        // before the line's last character (to Android the line's end is the next
        // line's start), which also keeps it before a break character.
        int offset = l.getOffsetForHorizontal(line, x);
        int end = l.getLineEnd(line);
        if (line < lines - 1 && end > l.getLineStart(line) && breakStart(l, line) == end
                && l.isRtlCharAt(end - 1) == (l.getParagraphDirection(line) == Layout.DIR_RIGHT_TO_LEFT)) {
            // A wrapped line whose last character is at the line's far edge: the
            // end of the line, its other edge, is the nearer caret from past the
            // character's middle on. Lines that end in the other direction keep
            // Android's caret: the nearest one on screen.
            float endX = wrappedEndX(l, line);
            if (offset == l.getOffsetForHorizontal(line, endX)
                    && Math.abs(x - endX) < Math.abs(x - l.getPrimaryHorizontal(offset))) {
                return packHit(end, true);
            }
        }
        return packHit(offset, false);
    }

    /**
     * The caret at {@code offset} (UTF-16) of a final layout, a box without
     * width as high as its line: x, y, height; empty without lines.
     * {@code upstream}: at the end of a wrapped line, the caret on that line
     * rather than at the start of the next. {@code density}: px per unit of the
     * result.
     */
    static float[] caretRect(Object layout, int offset, boolean upstream, float density) {
        if (!(layout instanceof Layout)) return new float[0];
        Layout l = geometry((Layout) layout);
        if (l.getLineCount() == 0) return new float[0];
        offset = Math.max(0, Math.min(offset, l.getText().length()));
        int line = l.getLineForOffset(offset);
        if (upstream && line > 0 && offset == l.getLineStart(line)) line--;
        // Never after a break character; the end of a wrapped line is not an
        // offset of its own to Android.
        int at = Math.min(offset, breakStart(l, line));
        float x = at == l.getLineEnd(line) && line < l.getLineCount() - 1
                ? wrappedEndX(l, line)
                : l.getPrimaryHorizontal(at);
        int top = l.getLineTop(line);
        return new float[] {x / density, top / density, (l.getLineBottom(line) - top) / density};
    }

    /**
     * The boxes of the characters {@code start}..{@code end} (UTF-16) of a final
     * layout, line high: per line one for each stretch of adjacent characters
     * (bidirectional text splits a range), through the line's end where the
     * range goes on past it; x, y, width, height each. Break characters and what
     * an ellipsis replaced have none. {@code density}: px per unit of the result.
     */
    static float[] rangeRects(Object layout, int start, int end, float density) {
        if (!(layout instanceof Layout)) return new float[0];
        Layout l = geometry((Layout) layout);
        start = Math.max(0, start);
        end = Math.min(end, l.getText().length());
        int lines = l.getLineCount();
        if (start >= end || lines == 0) return new float[0];
        Boxes boxes = new Boxes();
        for (int line = l.getLineForOffset(start); line < lines; line++) {
            int lineStart = l.getLineStart(line);
            if (lineStart >= end) break;
            int a = Math.max(start, lineStart), b = Math.min(end, breakStart(l, line));
            int first = boxes.count;
            if (l.getEllipsisCount(line) > 0) {
                int ellipsis = lineStart + l.getEllipsisStart(line);
                addRuns(l, line, a, Math.min(b, ellipsis), boxes);
                addRuns(l, line, Math.max(a, ellipsis + l.getEllipsisCount(line)), b, boxes);
            } else {
                addRuns(l, line, a, b, boxes);
            }
            boxes.merge(first);
        }
        return boxes.rects(density);
    }

    /**
     * Where a line's break begins: its end, or before the character that ends
     * it (a newline, a carriage return, a line or paragraph separator; "\r\n"
     * as one). Carets stay before it.
     */
    private static int breakStart(Layout l, int line) {
        int start = l.getLineStart(line), end = l.getLineEnd(line);
        if (end <= start) return end;
        CharSequence text = l.getText();
        char c = text.charAt(end - 1);
        if (c != '\n' && c != '\r' && c != '\u0085' && c != '\u2028' && c != '\u2029') return end;
        return c == '\n' && end - 1 > start && text.charAt(end - 2) == '\r' ? end - 2 : end - 1;
    }

    /**
     * The x of the end of a line that wrapped, past its last character and the
     * white space that hangs after it: the far edge of the line in its
     * paragraph's direction, as far from where Android starts the line as the
     * line is wide.
     */
    private static float wrappedEndX(Layout l, int line) {
        float width = l.getLineWidth(line);
        float start = l.getPrimaryHorizontal(l.getLineStart(line));
        return l.getParagraphDirection(line) == Layout.DIR_RIGHT_TO_LEFT ? start - width : start + width;
    }

    /**
     * The carets of {@code offset} on a line: Android's primary and secondary
     * ones, which differ where the direction changes (the end of one run, the
     * start of the next). A wrapped line's end is one of its own.
     */
    private static float[] edges(Layout l, int line, int offset) {
        if (offset == l.getLineEnd(line) && line < l.getLineCount() - 1) return new float[] {wrappedEndX(l, line)};
        float primary = l.getPrimaryHorizontal(offset), secondary = l.getSecondaryHorizontal(offset);
        return primary == secondary ? new float[] {primary} : new float[] {primary, secondary};
    }

    /** The boxes of the characters {@code a}..{@code b} of a line: one per run of one direction. */
    private static void addRuns(Layout l, int line, int a, int b, Boxes out) {
        float top = l.getLineTop(line), bottom = l.getLineBottom(line);
        int i = a;
        while (i < b) {
            boolean rtl = l.isRtlCharAt(i);
            int j = i + 1;
            while (j < b && l.isRtlCharAt(j) == rtl) j++;
            // The run's first character starts at one of the carets before it and its
            // last ends at one of those after it: the left edge is the first's and the
            // right edge the last's (the other way round right to left).
            float[] before = edges(l, line, i), after = edges(l, line, j);
            if (!addBox(rtl ? after : before, rtl ? before : after, top, bottom, out)
                    && j == l.getLineEnd(line) && line < l.getLineCount() - 1) {
                // A last run against the paragraph's direction does not end at the line's
                // end: its far edge is among the carets before it.
                float[] all = new float[before.length + after.length];
                System.arraycopy(before, 0, all, 0, before.length);
                System.arraycopy(after, 0, all, before.length, after.length);
                addBox(all, all, top, bottom, out);
            }
            i = j;
        }
    }

    /**
     * Adds the narrowest box from one of {@code lefts} to one of {@code rights}:
     * carets of other runs, which lie outside this one, make wider ones. False
     * when there is none (no width).
     */
    private static boolean addBox(float[] lefts, float[] rights, float top, float bottom, Boxes out) {
        float width = Float.MAX_VALUE, left = 0, right = 0;
        for (float lo : lefts) {
            for (float hi : rights) {
                if (hi > lo && hi - lo < width) {
                    width = hi - lo;
                    left = lo;
                    right = hi;
                }
            }
        }
        if (width == Float.MAX_VALUE) return false;
        out.add(left, top, right, bottom);
        return true;
    }

    /** Boxes being collected (left, top, right, bottom, px). */
    private static final class Boxes {
        float[] v = new float[16];
        int count;

        void add(float left, float top, float right, float bottom) {
            if ((count + 1) * 4 > v.length) v = java.util.Arrays.copyOf(v, v.length * 2);
            int o = count++ * 4;
            v[o] = left;
            v[o + 1] = top;
            v[o + 2] = right;
            v[o + 3] = bottom;
        }

        /** Joins the boxes from {@code first} on that touch (those of one line), left to right. */
        void merge(int first) {
            for (int i = first + 1; i < count; i++) {
                for (int j = i; j > first && v[(j - 1) * 4] > v[j * 4]; j--) {
                    for (int k = 0; k < 4; k++) {
                        float t = v[j * 4 + k];
                        v[j * 4 + k] = v[(j - 1) * 4 + k];
                        v[(j - 1) * 4 + k] = t;
                    }
                }
            }
            int out = first;
            for (int i = first; i < count; i++) {
                // Runs measured from different carets meet within a rounding error.
                if (out > first && v[i * 4] <= v[(out - 1) * 4 + 2] + 0.5f) {
                    v[(out - 1) * 4 + 2] = Math.max(v[(out - 1) * 4 + 2], v[i * 4 + 2]);
                } else {
                    System.arraycopy(v, i * 4, v, out * 4, 4);
                    out++;
                }
            }
            count = out;
        }

        /** x, y, width, height of each box, in units of {@code density} px. */
        float[] rects(float density) {
            float[] out = new float[count * 4];
            for (int i = 0; i < count; i++) {
                int o = i * 4;
                out[o] = v[o] / density;
                out[o + 1] = v[o + 1] / density;
                out[o + 2] = (v[o + 2] - v[o]) / density;
                out[o + 3] = (v[o + 3] - v[o + 1]) / density;
            }
            return out;
        }
    }

    /**
     * A hidden run ({@code visibility: "hidden"}): laid out as shown, nothing
     * of it drawn (its color emoji and shadow neither), left out of copies
     * and screen readers ({@link #shown}).
     */
    static final class Hidden extends android.text.style.CharacterStyle
            implements android.text.style.UpdateAppearance {
        @Override
        public void updateDrawState(TextPaint paint) {
            paint.setColor(0);
            paint.clearShadowLayer();
            paint.bgColor = 0;
        }
    }

    /** Every run draws opaque, without its shadow ({@link #drawCoverage}). Drawing is on the main thread only. */
    private static boolean coverage;

    /**
     * Draws the glyphs of {@code layout} opaque whatever their color (a transparent one too), without shadows or
     * hidden runs: the shape `backgroundClip: "text"` fills. Not a color filter on the layout's paint: TextLine draws
     * with a recycled copy of it, and {@code Paint.set} does not copy which filter the native paint has, so
     * only the first text would get it.
     */
    static void drawCoverage(Layout layout, android.graphics.Canvas canvas) {
        if (layout instanceof PlainLine) layout = ((PlainLine) layout).opaque();
        coverage = true;
        try {
            layout.draw(canvas);
        } finally {
            coverage = false;
        }
    }

    /** A run's color, but as {@link #drawCoverage} draws. */
    private static final class RunColor extends android.text.style.CharacterStyle
            implements android.text.style.UpdateAppearance {
        private final int color;

        RunColor(int color) {
            this.color = color;
        }

        @Override
        public void updateDrawState(TextPaint paint) {
            paint.setColor(coverage ? 0xff000000 : color);
            if (coverage) paint.clearShadowLayer();
        }
    }

    /** No attachment copies as anything ({@link #copied}). */
    static final int[] NO_COPIES = new int[0];
    static final String[] NO_COPY_TEXTS = new String[0];

    /**
     * The characters of {@code start..end} as a copy gives them: as
     * {@link #shown}, but an attachment whose offset is in {@code copyAt}
     * (ascending) as the text at the same index of {@code copyTexts}.
     */
    static String copied(CharSequence text, int start, int end, int[] copyAt, String[] copyTexts) {
        start = Math.max(0, Math.min(start, text.length()));
        end = Math.max(start, Math.min(end, text.length()));
        StringBuilder out = new StringBuilder(end - start);
        Spanned spanned = text instanceof Spanned ? (Spanned) text : null;
        int at = start;
        while (at < end) {
            int next = spanned == null ? end : spanned.nextSpanTransition(at, end, Hidden.class);
            if (spanned == null || spanned.getSpans(at, next, Hidden.class).length == 0) {
                for (int i = at; i < next; i++) {
                    char c = text.charAt(i);
                    if (c != '\uFFFC') {
                        if (c != '\u2060' || !isPaddingGlue(spanned, text, i)) out.append(c);
                        continue;
                    }
                    int copy = java.util.Arrays.binarySearch(copyAt, i);
                    if (copy >= 0 && copy < copyTexts.length) out.append(copyTexts[copy]);
                }
            }
            at = next;
        }
        return out.toString();
    }

    /**
     * Whether the character at {@code index} is the glue of a span's
     * padding: a U+2060 WORD JOINER beside an empty attachment or under one, as
     * `AttributedText::is_padding_glue` in nsh-core. The whole text answers,
     * not only the copied range: a range can start or end between the glue
     * and its attachment.
     */
    private static boolean isPaddingGlue(Spanned spanned, CharSequence text, int index) {
        return spanned != null && text.charAt(index) == '\u2060'
                && (emptyAttachmentAt(spanned, index - 1) || emptyAttachmentAt(spanned, index + 1)
                || emptyAttachmentAt(spanned, index));
    }

    /** Whether an empty attachment's placeholder is at {@code index}. */
    private static boolean emptyAttachmentAt(Spanned spanned, int index) {
        if (index < 0 || index >= spanned.length()) return false;
        for (Attachment attachment : spanned.getSpans(index, index + 1, Attachment.class)) {
            if (attachment.height <= 0 && spanned.getSpanStart(attachment) == index
                    && spanned.getSpanEnd(attachment) == index + 1) {
                return true;
            }
        }
        return false;
    }

    /**
     * The characters {@code start..end} of a laid out text as a screen
     * reader takes them: without hidden runs, attachments' placeholders
     * (the inline views are read on their own) and the glue of spans'
     * padding.
     */
    static String shown(CharSequence text, int start, int end) {
        return copied(text, start, end, NO_COPIES, NO_COPY_TEXTS);
    }

    /**
     * An attachment's placeholder: its size, placed in its line by its
     * `verticalAlign` (as `AttachmentAlignments::ascent` in nsh-core places it, with
     * the run's font metrics); the line grows to hold it. Draws nothing.
     */
    static final class Attachment extends android.text.style.ReplacementSpan {
        /** `verticalAlign`: on the baseline, at the font's top, at its bottom, in the middle. */
        static final int BASELINE = 0, TEXT_TOP = 1, TEXT_BOTTOM = 2, MIDDLE = 3;
        final int width, height, align;
        /** How far the baseline it stands on is raised above the line's (px; negative: lowered). */
        final int shift;
        /** How far its top is above the baseline (px; negative: below), set by {@link #getSize}. */
        int ascent;
        /** The ascent and descent of the font around it (px, as {@link Paint.FontMetricsInt}), set by {@link #getSize}. */
        int fontAscent, fontDescent;

        /**
         * `baseline`: how far below its top its own baseline is (px), which
         * stands on the line's (the first baseline of the text in it); negative: it has none, and
         * stands on its bottom edge. `shift`: how far the baseline it stands on is raised (px).
         */
        Attachment(int width, int height, int align, int baseline, int shift) {
            this.width = width;
            this.height = height;
            this.align = align;
            this.shift = shift;
            this.ascent = (baseline < 0 ? height : Math.min(baseline, height)) + shift;
        }

        @Override
        public int getSize(Paint paint, CharSequence text, int start, int end, Paint.FontMetricsInt fm) {
            if (align != BASELINE) {
                // The font around it, unrounded (as the other platforms read it).
                Paint.FontMetrics font = paint.getFontMetrics();
                switch (align) {
                    case TEXT_TOP:
                        ascent = Math.round(-font.ascent);
                        break;
                    case TEXT_BOTTOM:
                        ascent = Math.round(height - font.descent);
                        break;
                    default: {
                        android.graphics.Rect x = new android.graphics.Rect();
                        paint.getTextBounds("x", 0, 1, x);
                        ascent = Math.round((height - x.top) / 2f);
                        break;
                    }
                }
                ascent += shift;
            }
            Paint.FontMetricsInt font = fm != null ? fm : new Paint.FontMetricsInt();
            paint.getFontMetricsInt(font);
            fontAscent = font.ascent;
            fontDescent = font.descent;
            // The line holds it too.
            font.ascent = Math.min(font.ascent, -Math.max(0, ascent));
            font.top = Math.min(font.top, font.ascent);
            font.descent = Math.max(font.descent, height - ascent);
            font.bottom = Math.max(font.bottom, font.descent);
            return width;
        }

        @Override
        public void draw(android.graphics.Canvas canvas, CharSequence text, int start, int end, float x, int top, int y,
                int bottom, Paint paint) {}
    }

    /** Typeface and letter spacing of a run. */
    /** Underline / strikethrough of a run (drawn by {@link TextBox}). */
    static final class Decoration {
        final boolean underline, strike;
        final int color;
        final float sizePx;
        /** 0 solid, 1 double, 2 dotted, 3 dashed, 4 wavy. */
        final int style;
        /** Px; 0 is the font's. */
        final float thicknessPx;
        /** Px below the baseline; NaN is the font's. */
        final float offsetPx;
        /** Px the run's baseline is raised ({@link Shift}): its lines go with its glyphs. */
        final int shiftPx;

        Decoration(boolean underline, boolean strike, int color, float sizePx, int style, float thicknessPx,
                   float offsetPx, int shiftPx) {
            this.underline = underline;
            this.strike = strike;
            this.color = color;
            this.sizePx = sizePx;
            this.style = style;
            this.thicknessPx = thicknessPx;
            this.offsetPx = offsetPx;
            this.shiftPx = shiftPx;
        }

        /**
         * The pieces, in pairs of x, of a solid underline from {@code x1} to {@code x2} that skips ink
         * ({@code text-decoration-skip-ink: auto}): the first {@code count} values of {@code crossings} are pairs of
         * x where glyph ink crosses the line, in any order; each is widened by {@code pad} on both sides, and pieces
         * shorter than {@code min} left between them are dropped.
         */
        static float[] skipInk(float x1, float x2, float[] crossings, int count, float pad, float min) {
            if (count == 0) return x2 - x1 >= min ? new float[] {x1, x2} : new float[0];
            long[] order = new long[count / 2];
            for (int i = 0; i < order.length; i++) {
                // Sorted by left edge: the edge's sortable float bits above, the index below.
                int bits = Float.floatToIntBits(crossings[i * 2]);
                order[i] = ((long) (bits ^ ((bits >> 31) & 0x7fffffff)) << 32) | i;
            }
            java.util.Arrays.sort(order);
            float[] out = new float[order.length * 2 + 2];
            int n = 0;
            float at = x1;
            for (long o : order) {
                int i = (int) o;
                float left = crossings[i * 2] - pad, right = crossings[i * 2 + 1] + pad;
                if (left - at >= min) {
                    out[n++] = at;
                    out[n++] = Math.min(left, x2);
                }
                at = Math.max(at, right);
                if (at >= x2) break;
            }
            if (x2 - at >= min) {
                out[n++] = at;
                out[n++] = x2;
            }
            return java.util.Arrays.copyOf(out, n);
        }

        /**
         * {@code nsh_core::DecorationDashes}: the room between the dashes of a
         * dashed line {@code length} long and {@code thickness} thick, whose
         * dashes are three thicknesses long, with gaps near two widened or
         * narrowed so that the line starts and ends with a whole dash; 0 for a
         * line too short for two dashes, drawn whole.
         */
        static float dashGap(float length, float thickness) {
            float dash = thickness * 3, gap = thickness * 2;
            if (!(dash > 0 && length > 2 * dash)) return 0;
            // As many dashes as fit with gaps of at least `gap`, or one more
            // with narrower gaps: whichever gaps are nearer `gap`.
            float fewer = (float) Math.floor((length + gap) / (dash + gap));
            float wider = fewer > 1 ? (length - fewer * dash) / (fewer - 1) : Float.POSITIVE_INFINITY;
            float narrower = (length - (fewer + 1) * dash) / fewer;
            return narrower <= 0 || Math.abs(wider - gap) < Math.abs(narrower - gap) ? wider : narrower;
        }
    }

    /**
     * `verticalAlign` on a nested text (`sub`, `super`, a length): its run's
     * baseline raised by {@code shiftPx} (negative: lowered). TextLine draws
     * the glyphs off the baseline by {@link TextPaint#baselineShift}, which
     * no line metric counts, so as a {@link LineHeightSpan} it grows each
     * line it is on to hold the run's font where it moved it (set after the
     * other line height spans, so it chooses last), as CSS grows a line box
     * for a shifted inline box.
     */
    static final class Shift extends MetricAffectingSpan implements LineHeightSpan {
        final int shiftPx;
        /** The run's font, as {@link Paint.FontMetricsInt} (ascent negative). */
        private final int fontAscent, fontDescent;

        Shift(int shiftPx, int fontAscent, int fontDescent) {
            this.shiftPx = shiftPx;
            this.fontAscent = fontAscent;
            this.fontDescent = fontDescent;
        }

        @Override
        public void updateMeasureState(TextPaint paint) {
            paint.baselineShift -= shiftPx;
        }

        @Override
        public void updateDrawState(TextPaint paint) {
            paint.baselineShift -= shiftPx;
        }

        @Override
        public void chooseHeight(CharSequence text, int start, int end, int spanstartv, int v,
                                 Paint.FontMetricsInt fm) {
            // StaticLayout asks every line height span of the paragraph.
            if (text instanceof Spanned) {
                Spanned spanned = (Spanned) text;
                if (spanned.getSpanEnd(this) <= start || spanned.getSpanStart(this) >= end) return;
            }
            fm.ascent = Math.min(fm.ascent, fontAscent - shiftPx);
            fm.top = Math.min(fm.top, fm.ascent);
            fm.descent = Math.max(fm.descent, fontDescent - shiftPx);
            fm.bottom = Math.max(fm.bottom, fm.descent);
        }
    }

    /** A span background (`backgroundColor` on a nested text), drawn by
     * {@code TextBox} behind each line's part of its characters, as tall as
     * its fonts and the span's vertical padding. One covers the neighboring
     * runs of one span. */
    static final class Background {
        final int color;
        /** The span that set it: neighbors that look the same stay apart. */
        final int node;
        final float radiusPx;
        /** Room above the fonts' ascent and below their descent. */
        final float topPx, bottomPx;
        float ascentPx, descentPx;

        Background(int color, int node, float radiusPx, float topPx, float bottomPx, float ascentPx, float descentPx) {
            this.color = color;
            this.node = node;
            this.radiusPx = radiusPx;
            this.topPx = topPx;
            this.bottomPx = bottomPx;
            this.ascentPx = ascentPx;
            this.descentPx = descentPx;
        }

        boolean same(int color, int node, float radiusPx, float topPx, float bottomPx) {
            return this.color == color && this.node == node && this.radiusPx == radiusPx
                    && this.topPx == topPx && this.bottomPx == bottomPx;
        }
    }

    /** Android `letterSpacing` (em) for `spacing` and `fontSize` in matching units. */
    static float letterSpacing(float spacing, float fontSize) {
        return fontSize > 0f && spacing != 0f ? spacing / fontSize : 0f;
    }

    /** Horizontal {@link Gravity} for encoded `align` (`ALIGN_*`) and layout RTL flag. */
    static int horizontalGravity(int align, boolean rtl) {
        switch (align) {
            case ALIGN_LEFT:
                return Gravity.LEFT;
            case ALIGN_CENTER:
                return Gravity.CENTER_HORIZONTAL;
            case ALIGN_RIGHT:
                return Gravity.RIGHT;
            default:
                return rtl ? Gravity.RIGHT : Gravity.START;
        }
    }

    /** OpenType feature settings for `fontVariant` bits (`nsh_core::FontVariant`), or null. */
    static String features(int bits) {
        if (bits == 0) return null;
        StringBuilder b = new StringBuilder();
        String[] tags = {"smcp", "onum", "lnum", "tnum", "pnum"};
        for (int i = 0; i < tags.length; i++) {
            if ((bits & (1 << i)) == 0) continue;
            if (b.length() > 0) b.append(", ");
            b.append('\'').append(tags[i]).append('\'');
        }
        return b.toString();
    }

    private static final class FontSpan extends MetricAffectingSpan {
        private final int sizePx;
        private final Typeface typeface;
        private final float spacingPx;
        private final String features;
        /** {@link #paintAxes}. */
        private final String axes;

        FontSpan(int sizePx, Typeface typeface, float spacingPx, String features, String axes) {
            this.sizePx = sizePx;
            this.typeface = typeface;
            this.spacingPx = spacingPx;
            this.features = features;
            this.axes = axes;
        }

        private void apply(TextPaint paint) {
            paint.setTextSize(sizePx);
            if (paint.getTypeface() != typeface) {
                paint.setTypeface(typeface);
                // It drops the axes a paint holds, but getFontVariationSettings still returns them, and setting the same
                // ones again is skipped.
                if (axes != null) paint.setFontVariationSettings(null);
            }
            paint.setLetterSpacing(letterSpacing(spacingPx, paint.getTextSize()));
            paint.setFontFeatureSettings(features);
            // No work while it does not change: null on every paint before Android 16.
            paint.setFontVariationSettings(axes);
        }

        @Override
        public void updateMeasureState(TextPaint paint) {
            apply(paint);
        }

        @Override
        public void updateDrawState(TextPaint paint) {
            apply(paint);
        }
    }

    /**
     * A line {@code heightPx} tall whose top is at {@code v}, in whole pixels: the lines land on the grid of
     * exact multiples of the line height, rounded (59.72 px lines are 60, 59, 60, ... tall), so that a paragraph
     * of n lines is {@code round(n * heightPx)} tall, as n views of that height laid out one under another, and
     * not n times the rounded height (a TextView rounds each line: 22.75 dp at 2.625 is 60 px, 2.8 px more over ten
     * lines). A line off the grid (under a taller one) takes the nearest pixel.
     */
    static int linePixels(float heightPx, int v) {
        int nearest = Math.max(1, Math.round(heightPx));
        if (heightPx < 1) return nearest;
        int line = Math.round(v / heightPx);
        int pixels = Math.round((line + 1) * heightPx) - v;
        return pixels >= 1 && pixels >= Math.floor(heightPx) && pixels <= Math.ceil(heightPx) ? pixels : nearest;
    }

    /**
     * The paragraph's strut: a line of runs no larger than it takes its line box, as on iOS; a line with a larger
     * run or an attachment keeps its runs' {@link ExactLineHeight}s.
     */
    static final class Strut implements LineHeightSpan {
        private final int fontAscent, fontDescent, sizePx, runs;
        private final float lineHeightPx;
        private final int[] starts, ends, sizes;

        Strut(int fontAscent, int fontDescent, float lineHeightPx, int sizePx, int runs, int[] starts, int[] ends,
              int[] sizes) {
            this.fontAscent = fontAscent;
            this.fontDescent = fontDescent;
            this.lineHeightPx = lineHeightPx;
            this.sizePx = sizePx;
            this.runs = runs;
            this.starts = starts;
            this.ends = ends;
            this.sizes = sizes;
        }

        @Override
        public void chooseHeight(CharSequence text, int start, int end, int spanstartv, int v,
                                 Paint.FontMetricsInt fm) {
            if (fm.descent - fm.ascent <= 0) return;
            if (text instanceof Spanned && ((Spanned) text).getSpans(start, end, Attachment.class).length > 0) return;
            // The first run ending past the line's start.
            int lo = 0, hi = runs;
            while (lo < hi) {
                int mid = (lo + hi) >>> 1;
                if (ends[mid] <= start) lo = mid + 1;
                else hi = mid;
            }
            for (int i = lo; i < runs && starts[i] < end; i++) {
                if (sizes[i] > sizePx) return;
            }
            int extra = linePixels(lineHeightPx, v) - (fontDescent - fontAscent);
            int top = extra / 2;
            fm.ascent = fontAscent - top;
            fm.top = fm.ascent;
            fm.descent = fontDescent + extra - top;
            fm.bottom = fm.descent;
        }
    }

    /** `lineHeight`: every line exactly this tall, extra space split around the glyphs. */
    private static final class ExactLineHeight implements LineHeightSpan {
        private final float height;

        ExactLineHeight(float height) {
            this.height = height;
        }

        @Override
        public void chooseHeight(CharSequence text, int start, int end, int spanstartv, int v,
                                 Paint.FontMetricsInt fm) {
            int current = fm.descent - fm.ascent;
            if (current <= 0) return;
            int height = linePixels(this.height, v);
            Attachment[] attachments = text instanceof Spanned
                    ? ((Spanned) text).getSpans(start, end, Attachment.class)
                    : null;
            if (attachments != null && attachments.length > 0) {
                // A line holding attachments: the text's box (its font with
                // the line height spread around it) joined with what each
                // attachment reaches above and below the baseline, so the
                // line grows only where one is taller (a replaced inline box
                // in CSS) instead of being cut to the line height.
                int ascent = 0, descent = 0;
                for (Attachment a : attachments) {
                    int extra = height - (a.fontDescent - a.fontAscent);
                    int top = extra / 2;
                    ascent = Math.min(ascent, Math.min(a.fontAscent - top, -Math.max(0, a.ascent)));
                    descent = Math.max(descent, Math.max(a.fontDescent + extra - top, a.height - a.ascent));
                }
                fm.ascent = ascent;
                fm.top = ascent;
                fm.descent = descent;
                fm.bottom = descent;
                return;
            }
            int extra = height - current;
            int top = extra / 2;
            fm.ascent -= top;
            fm.top = fm.ascent;
            fm.descent += extra - top;
            fm.bottom = fm.descent;
        }
    }
}
