package com.longbridge.nsh;

import java.util.Arrays;

/**
 * Coverage for the size and part a covering image decodes at. Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/CoverDecode.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/CoverDecodeTest.java
 * java -cp target/java-tests com.longbridge.nsh.CoverDecodeTest
 * </pre>
 */
public final class CoverDecodeTest {
    /** Fractions of the free space on both axes ({@link CoverDecode#place}'s bit 2). */
    private static final int FRACTIONS = 2 | (2 << 2);

    public static void main(String[] args) {
        // A 780 × 5064 screenshot covering a 468 × 300 view fills its width: 468 / 780 of its height.
        CoverDecode.Box card = new CoverDecode.Box(468, 300, 0.5f, 0.5f, FRACTIONS);
        check("a tall image covering a wide view decodes to fill its width", CoverDecode.side(468, card, 780, 5064) == 3039);
        check("an image not covering decodes to the view's longer side", CoverDecode.side(468, null, 780, 5064) == 468);
        check("an image of the view's shape decodes to the view's longer side",
                CoverDecode.side(468, card, 1560, 1000) == 468);
        check("a covering decode stops at the largest side",
                CoverDecode.side(468, card, 100, 90_000) == CoverDecode.MAX_SIDE);
        check("an image with no size decodes to the view's longer side", CoverDecode.side(468, card, 0, 0) == 468);

        check("the tall image is not downsampled below the view's width", CoverDecode.sample(780, 5064, 468, card) == 1);
        check("without covering the tall image is downsampled to the view's longer side",
                CoverDecode.sample(780, 5064, 468, null) == 8);
        check("an image larger than needed is still downsampled", CoverDecode.sample(3120, 2000, 468, card) == 4);
        int sample = CoverDecode.sample(100, 90_000, 468, card);
        check("a covering decode stays within the side limit", 90_000 / sample <= CoverDecode.MAX_SIDE);
        // Filling a 10 × 4000 view asks for 5000 × 4000 (80 MiB), past the byte limit.
        CoverDecode.Box tall = new CoverDecode.Box(10, 4_000, 0.5f, 0.5f, FRACTIONS);
        check("a covering decode stays within the byte limit", CoverDecode.sample(10_000, 8_000, 4_000, tall) == 4);

        int[] exact = CoverDecode.size(780, 5064, 468, card);
        check("the tall image is scaled to exactly fill the view's width", exact[0] == 468 && exact[1] == 3039);
        check("an image not covering keeps its power-of-two size", CoverDecode.size(780, 5064, 468, null) == null);
        exact = CoverDecode.size(200, 1300, 468, card);
        check("a covering decode is never enlarged past the image", exact[0] == 200 && exact[1] == 1300);
        exact = CoverDecode.size(10_000, 8_000, 4_000, tall);
        check("an exact covering decode stays within the byte limit",
                (long) exact[0] * exact[1] * 4 <= CoverDecode.MAX_BYTES && exact[0] >= 4_500);

        // The part the view shows, placed as `ImageBox` draws it.
        check("a centered tall image keeps its middle",
                Arrays.equals(CoverDecode.visiblePart(780, 5064, card), new int[] {0, 2282, 780, 500}));
        CoverDecode.Box top = new CoverDecode.Box(468, 300, 0.5f, 0, FRACTIONS);
        check("a top-placed tall image keeps its top",
                Arrays.equals(CoverDecode.visiblePart(780, 5064, top), new int[] {0, 0, 780, 500}));
        CoverDecode.Box bottom = new CoverDecode.Box(468, 300, 0.5f, 1, FRACTIONS);
        check("a bottom-placed tall image keeps its bottom",
                Arrays.equals(CoverDecode.visiblePart(780, 5064, bottom), new int[] {0, 4564, 780, 500}));
        check("an image of the view's shape keeps all of it", CoverDecode.visiblePart(936, 600, card) == null);
        CoverDecode.Box moved = new CoverDecode.Box(468, 300, 10, 0, 2 << 2);
        check("a position with lengths keeps the whole image",
                !moved.crop && CoverDecode.visiblePart(780, 5064, moved) == null);
        check("a zero length still crops", new CoverDecode.Box(468, 300, 0, 0.5f, 2 << 2).crop);
        CoverDecode.Box gap = new CoverDecode.Box(468, 300, 0.5f, 1.5f, FRACTIONS);
        check("a position leaving a gap keeps the whole image", gap.crop && CoverDecode.visiblePart(780, 5064, gap) == null);
        check("each position of a cropped decode is its own image", !top.key().equals(bottom.key()));
        check("a whole decode's key has no position", CoverDecode.Box.whole(468, 300).key().equals("c468x300"));

        int[] size = CoverDecode.partSize(new int[] {0, 2282, 780, 500}, card);
        check("a part decodes at the view's pixels", size[0] == 468 && size[1] == 300);
        check("a part is sampled no smaller than the view", CoverDecode.partSample(new int[] {0, 0, 780, 500}, size) == 1);
        check("a large part is sampled down", CoverDecode.partSample(new int[] {0, 0, 3120, 2000}, size) == 4);
        size = CoverDecode.partSize(new int[] {0, 0, 200, 128}, card);
        check("a part smaller than the view is not enlarged", size[0] == 200 && size[1] == 128);
        size = CoverDecode.partSize(new int[] {0, 0, 10_000, 8_000}, new CoverDecode.Box(5_000, 4_000, 0.5f, 0.5f, FRACTIONS));
        check("a part stays within the byte limit", (long) size[0] * size[1] * 4 <= CoverDecode.MAX_BYTES);

        // A view of another shape, or a larger one, needs another crop.
        check("the same view keeps its crop", !CoverDecode.outdated(top, 468, 300));
        check("a smaller view of the same shape keeps its crop", !CoverDecode.outdated(top, 234, 150));
        check("a view of another shape needs another crop", CoverDecode.outdated(top, 468, 400));
        check("a larger view needs another crop", CoverDecode.outdated(top, 936, 600));
        check("a whole decode is never outdated", !CoverDecode.outdated(moved, 468, 400));

        check("placing matches CSS object-position: a fraction of the free space", CoverDecode.place(-100, 0.25f, 2) == -25);
        check("placing matches CSS object-position: a length from the end", CoverDecode.place(-100, 10, 1) == -110);

        System.out.println("CoverDecodeTest: PASS");
    }

    private static void check(String name, boolean ok) {
        if (!ok) throw new AssertionError(name);
    }
}
