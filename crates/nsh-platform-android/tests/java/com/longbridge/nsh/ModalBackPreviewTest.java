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
        // A sheet resting at a detent is held there by its own translation:
        // the preview goes on from it, and a cancelled gesture ends there.
        ModalBackPreview.Held place = new ModalBackPreview.Held(1072);
        check("follows from its own place", place.write(place.rest(1072) + 40) == 1112);
        check("the preview's own write is not taken over", !place.takenOver(1112));
        check("the core writing its own place again takes over", place.takenOver(1072));
        check("does not add up over frames", place.write(place.rest(1112) + 90) == 1162);
        check("ends at its own place", place.rest(1162) == 1072);
        // The core moves it under the gesture (its spring, its exit).
        check("the core's write takes over", place.takenOver(600));
        check("goes on from the core's place", place.write(place.rest(600) + 90) == 690);
        check("and ends there", place.rest(690) == 600);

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

        // A cancelled gesture settles back to rest at once.
        preview.release(0, 0);
        check("a settle starts where the gesture ended", preview.settle(0) && preview.eased() == 1f);
        check("half its time is half the travel", preview.settle(ModalBackPreview.SETTLE_MS / 2)
                && Math.abs(preview.eased() - 0.5f) < 1e-6);
        check("ends at rest", !preview.settle(ModalBackPreview.SETTLE_MS) && preview.atRest());

        // A completed one waits for the app to close the dialog, and settles if it does not.
        long hold = ModalBackPreview.HOLD_MS, settle = ModalBackPreview.SETTLE_MS;
        preview.follow(1f);
        preview.release(0, hold);
        check("waits", preview.settle(hold - 1) && preview.eased() == 1f);
        check("then settles", preview.settle(hold + settle / 2) && preview.eased() < 1f);
        check("declined, it ends at rest", !preview.settle(hold + settle) && preview.atRest());

        // A sheet's exit, from where the gesture left it: every frame's top is below the last one's.
        for (long late : new long[] {0, 48, 160}) {
            preview.follow(1f);
            preview.release(0, hold);
            ModalBackPreview.Held sheet = new ModalBackPreview.Held(0);
            float top = 0;
            for (long now = 0; now <= late + settle; now += 16) {
                check("shows until it is gone", preview.settle(now));
                float at = top;
                if (now > late) {
                    float t = (now - late) / (float) settle;
                    at = 314 * t * t * t;
                    preview.moved(now, true);
                }
                at = sheet.write(sheet.rest(at) + preview.translationY(density, false));
                if (now == 0) check("leaves from where the finger left it", at == 58f * density);
                if (late <= hold) check("never back up (" + late + ", " + now + ")", at >= top);
                top = at;
            }
            check("goes on down", top > 58f * density && preview.leaving());
            // Stopped short of leaving (the app went on to a lower detent): settles there.
            check("still there, it settles", !preview.settle(late + settle + hold + settle) && preview.atRest());
        }

        // A side sheet leaves another way, and one opened again comes back: no waiting.
        preview.follow(1f);
        preview.release(0, hold);
        preview.moved(16, false);
        check("settles as it leaves", preview.settle(16 + settle / 2) && Math.abs(preview.eased() - 0.5f) < 1e-6);
        preview.moved(16 + settle / 2, false);
        check("and does not start over", !preview.settle(16 + settle) && preview.atRest());

        check("a side sheet's exit is no hold", !preview.leaving());

        // Cancelled, the sheet going to a lower detent does not hold the follow.
        preview.follow(1f);
        preview.release(0, 0);
        preview.moved(16, true);
        check("a cancelled gesture settles all the same", !preview.leaving()
                && !preview.settle(settle) && preview.atRest());

        // Reset lands at rest at once.
        preview.follow(1f);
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
