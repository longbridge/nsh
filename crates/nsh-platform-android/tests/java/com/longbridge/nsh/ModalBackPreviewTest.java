package com.longbridge.nsh;

/**
 * Coverage for the modal predictive-back preview's mapping: the gesture's
 * progress eased to how far the dialog's content follows it (down, shrunk,
 * dimmed), and back to rest. Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/ModalBackPreview.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/ModalBackPreviewTest.java
 * java -cp target/java-tests com.longbridge.nsh.ModalBackPreviewTest
 * </pre>
 */
public final class ModalBackPreviewTest {
    public static void main(String[] args) {
        ModalBackPreview preview = new ModalBackPreview();
        float density = 3f;

        // At rest nothing follows.
        check("at rest", preview.atRest());
        check("no travel at rest", preview.translationY(density, false) == 0);
        check("no shrink at rest", preview.scale(false) == 1f);
        check("no dim at rest", preview.alpha() == 1f);

        // Full progress: the whole follow.
        preview.follow(1f);
        check("full progress eases to 1", preview.eased() == 1f);
        check("full travel", preview.translationY(density, false) == 58f * density);
        check("full shrink", preview.scale(false) == 0.95f);
        check("full dim", preview.alpha() == 0.9f);

        // Halfway in progress is most of the way in travel (square-root ease).
        preview.follow(0.25f);
        check("a quarter progress eases to a half", preview.eased() == 0.5f);
        check("half travel", preview.translationY(density, false) == 29f * density);
        check("half shrink", preview.scale(false) == 0.975f);
        check("half dim", preview.alpha() == 0.95f);

        // Progress is clamped to what the system reports.
        preview.follow(1.5f);
        check("over-full progress clamps to full", preview.eased() == 1f);
        preview.follow(-0.5f);
        check("negative progress clamps to rest", preview.atRest());

        // A fade presentation (a centered card) travels less and does not shrink.
        preview.follow(1f);
        check("fade travel", preview.translationY(density, true) == 58f * 0.4f * density);
        check("fade does not shrink", preview.scale(true) == 1f);
        check("fade dims as a sheet", preview.alpha() == 0.9f);

        // A settle walks the follow back to rest; reset lands there at once.
        preview.setEased(preview.eased() * 0.5f);
        check("a settle frame halves the travel",
                preview.translationY(density, false) == 29f * density);
        preview.reset();
        check("reset is at rest", preview.atRest());
        check("reset does not travel", preview.translationY(density, false) == 0);

        // Panel selection: the full-bounds backdrop behind stays fixed;
        // side and top panels get no downward preview, while bottom sheets
        // and centered cards follow.
        int rootW = 400;
        int rootH = 800;
        check("no children, no panels",
                ModalBackPreview.panels(new int[] {}, new int[] {}, new int[] {}, new int[] {},
                        rootW, rootH).length == 0);
        check("a lone full-bounds child is ambiguous",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}}), new boolean[] {false}));
        check("a lone content child follows",
                eq(panels(rootW, rootH, new int[][] {{40, 200, 360, 600}}), new boolean[] {true}));
        check("backdrop then bottom sheet",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {0, 480, rootW, rootH}}),
                        new boolean[] {false, true}));
        check("backdrop then centered card",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {40, 200, 360, 600}}),
                        new boolean[] {false, true}));
        check("backdrop then full-height centered card or max-width sheet",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {40, 0, 360, rootH}}),
                        new boolean[] {false, true}));
        check("backdrop then a full-bounds panel wrapper",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {0, 0, rootW, rootH}}),
                        new boolean[] {false, true}));
        check("backdrop then left panel",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {0, 0, 300, rootH}}),
                        new boolean[] {false, false}));
        check("backdrop then right panel",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {100, 0, rootW, rootH}}),
                        new boolean[] {false, false}));
        check("backdrop then top panel",
                eq(panels(rootW, rootH, new int[][] {{0, 0, rootW, rootH}, {0, 0, rootW, 240}}),
                        new boolean[] {false, false}));
        check("no backdrop: all content follows",
                eq(panels(rootW, rootH, new int[][] {{40, 120, 360, 320}, {0, 480, rootW, rootH}}),
                        new boolean[] {true, true}));
        check("backdrop then two panels",
                eq(panels(rootW, rootH, new int[][] {
                        {0, 0, rootW, rootH}, {40, 120, 360, 320}, {0, 480, rootW, rootH}}),
                        new boolean[] {false, true, true}));

        System.out.println("ModalBackPreviewTest: ok");
    }

    private static boolean[] panels(int rootW, int rootH, int[][] rects) {
        int n = rects.length;
        int[] left = new int[n];
        int[] top = new int[n];
        int[] right = new int[n];
        int[] bottom = new int[n];
        for (int i = 0; i < n; i++) {
            left[i] = rects[i][0];
            top[i] = rects[i][1];
            right[i] = rects[i][2];
            bottom[i] = rects[i][3];
        }
        return ModalBackPreview.panels(left, top, right, bottom, rootW, rootH);
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }

    private static boolean eq(boolean[] a, boolean[] b) {
        if (a.length != b.length) return false;
        for (int i = 0; i < a.length; i++) {
            if (a[i] != b[i]) return false;
        }
        return true;
    }
}
