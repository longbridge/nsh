package com.longbridge.nsh;

import java.io.PrintWriter;
import java.io.StringWriter;
import java.util.ArrayList;
import java.util.List;
import java.util.spi.ToolProvider;

/**
 * {@code ScrollBy}: sub-pixel fractional remainders carry across consecutive
 * incremental calls instead of rounding away to zero, and an active
 * {@code ZScroll} glide shifts smoothly with {@code ScrollBy} across
 * {@code computeScroll()} frames instead of snapping back. Plain JDK:
 *
 * <pre>
 * javac --release 17 -classpath $ANDROID_HOME/platforms/android-35/android.jar -d target/java-tests \
 *   $(find crates/nsh-platform-android/java crates/nsh-platform-android/tests/java -name '*.java')
 * java -cp target/java-tests com.longbridge.nsh.ScrollByTest
 * </pre>
 */
public final class ScrollByTest {
    private static final List<String> failures = new ArrayList<>();

    public static void main(String[] args) {
        testSubpixelCarry();
        testZScrollGlideShift();
        testBytecodeWiring();
        if (!failures.isEmpty()) throw new AssertionError(String.join("; ", failures));
        System.out.println("ScrollByTest: all passed");
    }

    private static void testSubpixelCarry() {
        // 10 consecutive 0.4 px ScrollBy calls must advance scrollY by 4 px instead of 0 px.
        ScrollBox.Carry carry = new ScrollBox.Carry();
        int scrollY = 0;
        for (int i = 0; i < 10; i++) {
            scrollY += carry.stepY(0.4f);
        }
        check("10 x 0.4f px advances scrollY by 4", scrollY == 4);
        check("residual y carry returns to zero", Math.abs(carry.y) < 1e-5f);

        // Same along X and in the negative direction.
        int scrollX = 100;
        for (int i = 0; i < 10; i++) {
            scrollX += carry.stepX(-0.4f);
        }
        check("10 x -0.4f px moves scrollX by -4", scrollX == 96);
        check("residual x carry returns to zero", Math.abs(carry.x) < 1e-5f);

        // Mixed fractional steps (e.g. non-integer density scaling) accumulate without drift.
        carry.reset();
        int mixed = 0;
        for (int i = 0; i < 10; i++) {
            mixed += carry.stepY(1.3f);
        }
        check("10 x 1.3f px advances by 13", mixed == 13);

        // Half-pixel boundary: 0.5f leaves -0.5f carry and a subsequent 0f step must not oscillate.
        carry.reset();
        check("0.5f rounds to 1", carry.stepX(0.5f) == 1);
        check("0f after 0.5f stays 0", carry.stepX(0f) == 0);
        check("second 0.5f completes 1 without extra step", carry.stepX(0.5f) == 0);

        // Clearing carry on user touch (ACTION_DOWN) or absolute scrollToPx drops stale remainder.
        carry.reset();
        check("first 0.4f rounds to 0 and keeps remainder", carry.stepY(0.4f) == 0);
        check("remainder held before reset", Math.abs(carry.y - 0.4f) < 1e-5f);
        carry.reset();
        check("after reset, another 0.4f still rounds to 0 instead of 1", carry.stepY(0.4f) == 0);
        check("next 0.4f without reset advances by 1", carry.stepY(0.4f) == 1);
    }

    private static void testZScrollGlideShift() {
        // Active fling frames advance from 100 -> 140 -> 170 -> 190; a ScrollBy of (+20, +50)
        // arrives after frame 1 and must shift all remaining frames instead of snapping back.
        ScrollBox.GlideShift shift = new ScrollBox.GlideShift();
        int[] curveX = {50, 70, 85, 95};
        int[] curveY = {100, 140, 170, 190};
        int maxX = 400, maxY = 500;

        check("frame 0 x unshifted", shift.applyX(curveX[0], maxX, false) == 50);
        check("frame 0 y unshifted", shift.applyY(curveY[0], maxY, false) == 100);

        shift.shift(20, 50, true);
        check("frame 1 x shifted smoothly", shift.applyX(curveX[1], maxX, false) == 90);
        check("frame 1 y shifted smoothly", shift.applyY(curveY[1], maxY, false) == 190);

        // A second ScrollBy during the same glide accumulates cleanly.
        shift.shift(-5, 25, true);
        check("frame 2 x keeps cumulative shift", shift.applyX(curveX[2], maxX, false) == 100);
        check("frame 2 y keeps cumulative shift", shift.applyY(curveY[2], maxY, false) == 245);
        check("frame 3 x keeps cumulative shift", shift.applyX(curveX[3], maxX, false) == 110);
        check("frame 3 y keeps cumulative shift", shift.applyY(curveY[3], maxY, false) == 265);

        // When bounces is false, a shifted glide clamps cleanly within [0, max].
        shift.reset();
        shift.shift(500, 600, true);
        check("non-bouncing shift clamps at maxX", shift.applyX(100, maxX, false) == maxX);
        check("non-bouncing shift clamps at maxY", shift.applyY(100, maxY, false) == maxY);
        shift.reset();
        shift.shift(-200, -300, true);
        check("non-bouncing shift clamps at 0 along X", shift.applyX(50, maxX, false) == 0);
        check("non-bouncing shift clamps at 0 along Y", shift.applyY(50, maxY, false) == 0);

        // When bounces is true and shift is zero, overscroll / springBack past [0, max] is preserved.
        shift.reset();
        check("bouncing unshifted preserves negative springBack offset", shift.applyY(-35, maxY, true) == -35);
        check("bouncing unshifted preserves positive overfling offset", shift.applyY(maxY + 40, maxY, true) == maxY + 40);

        // When bounces is true and a ScrollBy shifted the glide, clamp to [0, max] so the
        // finished OverScroller curve cannot strand ZScroll outside bounds without a springBack.
        shift.reset();
        shift.shift(0, -300, true);
        check("bouncing shifted upward fling clamps at 0 instead of stranding at -300",
                shift.applyY(0, maxY, true) == 0);
        check("unshifted x axis still preserves bounce when only y shifted",
                shift.applyX(-25, maxX, true) == -25);
        shift.reset();
        shift.shift(200, 200, true);
        check("bouncing shifted fling clamps at maxX", shift.applyX(350, maxX, true) == maxX);
        check("bouncing shifted fling clamps at maxY", shift.applyY(400, maxY, true) == maxY);
        shift.reset();
        shift.shift(-200, 0, true);
        check("bouncing shifted x fling clamps at 0", shift.applyX(50, maxX, true) == 0);

        // Finished glide ignores ScrollBy shifts; reset clears shift for a new fling or stop().
        shift.reset();
        shift.shift(30, 40, false);
        check("inactive glide ignores x shift", shift.x == 0);
        check("inactive glide ignores y shift", shift.y == 0);

        shift.shift(30, 40, true);
        check("active glide records shift", shift.x == 30 && shift.y == 40);
        shift.reset();
        check("reset clears shift for new fling or stop", shift.x == 0 && shift.y == 0);
        check("post-reset frame uses unshifted curve", shift.applyY(120, maxY, false) == 120);
    }

    private static void testBytecodeWiring() {
        String mounter = bytecode("Mounter");
        String apply = method(mounter, "apply(byte[], java.lang.Object[], long);");
        check("Mounter.apply passes unrounded floats to ScrollBox.scrollByPx",
                apply.contains("ScrollBox.scrollByPx:(FF)V"));

        String scrollBox = bytecode("ScrollBox");
        String scrollBy = method(scrollBox, "scrollByPx(float, float);");
        check("ScrollBox.scrollByPx steps carryX", scrollBy.contains("ScrollBox$Carry.stepX:(F)I"));
        check("ScrollBox.scrollByPx steps carryY", scrollBy.contains("ScrollBox$Carry.stepY:(F)I"));
        check("ScrollBox.scrollByPx clamps ZScroll via scrollByTo",
                scrollBy.contains("ScrollBox$ZScroll.scrollByTo:(II)V"));
        check("ScrollBox.scrollByPx shifts ZScroll glide", scrollBy.contains("ScrollBox$ZScroll.shiftGlide:(II)V"));

        String payOwed = method(scrollBox, "payOwed();");
        check("ScrollBox.payOwed clamps ZScroll via scrollByTo",
                payOwed.contains("ScrollBox$ZScroll.scrollByTo:(II)V"));

        String dispatch = method(scrollBox, "dispatchTouchEvent(android.view.MotionEvent);");
        check("ScrollBox.dispatchTouchEvent resets carry on ACTION_DOWN",
                dispatch.contains("ScrollBox$Carry.reset:()V"));
        String scrollTo = method(scrollBox, "scrollToPx(int, int, boolean);");
        check("ScrollBox.scrollToPx resets carry", scrollTo.contains("ScrollBox$Carry.reset:()V"));
        String rescale = method(scrollBox, "rescale(float);");
        check("ScrollBox.rescale resets carry", rescale.contains("ScrollBox$Carry.reset:()V"));
        String onLayout = method(scrollBox, "onLayout(boolean, int, int, int, int);");
        check("ScrollBox.onLayout resets carry when rescale applies", onLayout.contains("ScrollBox$Carry.reset:()V"));

        // The SDK's OverScroller is a stub on the JDK, so only which axis each view asks for shows here.
        String glide = "\\s+\\d+: invokespecial[^\\n]*ScrollBox\\$Glide.\"<init>\"";
        check("VScroll asks for a vertical Glide", java.util.regex.Pattern.compile("iconst_1" + glide).matcher(bytecode("ScrollBox$VScroll")).find());
        check("HScroll asks for a horizontal Glide", java.util.regex.Pattern.compile("iconst_0" + glide).matcher(bytecode("ScrollBox$HScroll")).find());

        String zScroll = bytecode("ScrollBox$ZScroll");
        String computeScroll = method(zScroll, "computeScroll();");
        check("ZScroll.computeScroll applies glideShift X",
                computeScroll.contains("ScrollBox$GlideShift.applyX:(IIZ)I"));
        check("ZScroll.computeScroll applies glideShift Y",
                computeScroll.contains("ScrollBox$GlideShift.applyY:(IIZ)I"));
        String scrollByTo = method(zScroll, "scrollByTo(int, int);");
        check("ZScroll.scrollByTo clamps both axes within bounds",
                count(scrollByTo, "Method clamp:(II)I") == 2);
        String shiftGlide = method(zScroll, "shiftGlide(int, int);");
        check("ZScroll.shiftGlide delegates to GlideShift.shift",
                shiftGlide.contains("ScrollBox$GlideShift.shift:(IIZ)V"));
        String stop = method(zScroll, "stop();");
        check("ZScroll.stop resets glideShift", stop.contains("ScrollBox$GlideShift.reset:()V"));
        String comeToRest = method(zScroll, "comeToRest();");
        check("ZScroll.comeToRest resets glideShift before springBack",
                comeToRest.contains("ScrollBox$GlideShift.reset:()V"));
        String release = method(zScroll, "release();");
        check("ZScroll.release resets glideShift before fling and springBack",
                count(release, "ScrollBox$GlideShift.reset:()V") >= 2);
    }

    private static int count(String text, String needle) {
        int n = 0, at = 0;
        while ((at = text.indexOf(needle, at)) >= 0) {
            n++;
            at += needle.length();
        }
        return n;
    }

    private static void check(String what, boolean ok) {
        if (!ok) failures.add(what);
    }

    private static String method(String code, String signature) {
        int start = code.indexOf(" void " + signature);
        if (start < 0) start = code.indexOf(" boolean " + signature);
        if (start < 0) throw new AssertionError("missing method: " + signature);
        int end = code.indexOf("\n\n", start);
        return end < 0 ? code.substring(start) : code.substring(start, end);
    }

    private static String bytecode(String name) {
        StringWriter out = new StringWriter();
        PrintWriter writer = new PrintWriter(out);
        int status = ToolProvider.findFirst("javap").orElseThrow().run(writer, writer, "-p", "-c",
                "-classpath", System.getProperty("java.class.path"), "com.longbridge.nsh." + name);
        if (status != 0) throw new AssertionError(out.toString());
        return out.toString().replace("\r\n", "\n");
    }
}
