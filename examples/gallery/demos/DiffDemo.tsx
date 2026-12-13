import { fontScale, type InputRef, signal, Text, View } from "nsh";
import { DiffView, type DiffSearchResult, type DiffStats, type DiffViewRef, Input } from "nsh/base";
import { Button as GalleryButton, colors, desktop, DiffHunkActions, diffHunkTone, diffViewStyles, fieldLook, fieldSize, fieldText, Icon, Segmented, terminal } from "../ui";

// `nsh/base`'s `DiffView` lays the two texts out, highlights what changed
// within lines and collapses what did not; the texts are the app's: a
// change reverted or kept is reported (`onChange`) and set back here. The
// actions on each change and the navigator above are the app's, calling
// the ref.

const OLD = `import { signal, Text, View } from "nsh";

/** A counter that starts at zero. */
export function Counter() {
  const count = signal(0);
  const label = () => "Count: " + count();
  return (
    <View onPress={() => count.set(count() + 1)}>
      <Text>{label()}</Text>
    </View>
  );
}

/** Formats a number for the badge. */
function badge(n: number) {
  return n > 99 ? "99+" : String(n);
}

/** The step of each press. */
const STEP = 1;

export default Counter;
`;

const NEW = `import { computed, signal, Text, View } from "nsh";

/** A counter that starts at \`initial\`. */
export function Counter(props: { initial?: number }) {
  const count = signal(props.initial ?? 0);
  const label = computed(() => \`Count: \${count()}\`);
  return (
    <View onPress={() => count.set(count() + STEP)} class="p-4">
      <Text>{label()}</Text>
    </View>
  );
}

/** Formats a number for the badge. */
function badge(n: number) {
  return n > 999 ? "999+" : String(n);
}

/** The step of each press. */
const STEP = 2;

export default Counter;
`;

/** How many lines `text` has. */
const lineCount = (text: string) => text.split("\n").length;

// Long, unwrapped lines: at a larger system text size (`fontScale`) each must
// stay on its own row, never wrap over the next (#1803).
const LONG_OLD = Array.from({ length: 24 }, (_, i) => `export const value${i} = ${i}; // a long unwrapped filler line number ${i}`).join("\n");
const LONG_NEW = LONG_OLD.replace("value9 = 9;", "value9 = 9090;");

const PATCH = `diff --git a/src/layout.rs b/src/layout.rs
--- a/src/layout.rs
+++ b/src/layout.rs
@@ -12,6 +12,7 @@ impl Layout {
     pub fn measure(&mut self, node: NodeId, available: Size) -> Size {
         let style = self.style(node);
-        let size = taffy::compute(style, available);
+        let size = taffy::compute(style, available)
+            .max(style.min_size);
         self.cache.insert(node, size);
         size
     }
@@ -40,5 +41,5 @@ impl Layout {
     fn invalidate(&mut self, node: NodeId) {
-        self.cache.remove(&node);
+        self.cache.retain(|id, _| *id != node);
         for child in self.children(node) {
             self.invalidate(child);
         }
diff --git a/src/tree.rs b/src/tree.rs
--- a/src/tree.rs
+++ b/src/tree.rs
@@ -24,3 +24,4 @@ impl Tree {
     pub fn clear(&mut self) {
         self.nodes.clear();
+        self.cache.clear();
     }
`;

/** A small secondary button (the gallery's `Button`, `buttonLook`). */
function Tool(props: { label: string; name: string; onPress: () => void; disabled?: boolean }) {
  return <GalleryButton label={props.name} accessibilityLabel={props.label} variant="secondary" size="small" disabled={props.disabled} onPress={props.onPress} />;
}

/**
 * Diff: `nsh/base`'s `DiffView` of an edited component, split or
 * unified, with a navigator between the changes, Revert and Keep on each
 * change, and a searchable `git diff` patch spanning two files.
 */
export function DiffDemo() {
  const source = signal<"texts" | "long" | "patch">("texts");
  // Split while both sides have room; a narrow window starts unified, its
  // lines as wide as the view, so a change's actions cover less of them.
  const layout = signal<"split" | "unified">(desktop() ? "split" : "unified");
  const oldValue = signal(OLD);
  const newValue = signal(NEW);
  const stats = signal<DiffStats>({ added: 0, deleted: 0, hunks: 0 });
  const current = signal(0);
  const last = signal("");
  let diff: DiffViewRef | undefined;

  // The counts follow the texts: the view reports them as it diffs.
  const counted = ({ stats: s }: { stats: DiffStats }) => {
    stats.set(s);
    current.set(Math.min(current(), Math.max(0, s.hunks - 1)));
  };

  const go = (index: number) => {
    current.set(index);
    diff?.goToHunk(index);
  };

  function Patch() {
    const query = signal("");
    const result = signal<DiffSearchResult>({ count: 0 });
    let input: InputRef | undefined;
    let patch!: DiffViewRef;
    const next = () => patch.findNext();
    const matches = () => {
      if (!query()) return "Try “cache”";
      const { count, current, error } = result();
      if (error) return "Invalid query";
      if (count === 0) return "No matches";
      if (current != null) return `${current + 1} of ${count}`;
      return count === 1 ? "1 match" : `${count} matches`;
    };

    return (
      <>
        <View class="gap-2 border-b border-border p-3 @md:flex-row @md:items-center @md:gap-3">
          <View class="@md:flex-1">
            <View {...fieldLook({ invalid: () => !!result().error })} onPress={() => input?.focus()} focusable={false}>
              <If when={!terminal}>
                <View style={{ paddingStart: fieldSize.pad }}>
                  <Icon name="search" size={fieldSize.font} tint={colors.muted} />
                </View>
              </If>
              <Input
                ref={(node) => (input = node)}
                accessibilityLabel="Find in patch"
                placeholder="Find in patch"
                value={query()}
                onChange={({ value }) => query.set(value)}
                onSubmit={next}
                submitBehavior="submit"
                returnKeyType="search"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldText({ inWell: true }), paddingStart: 8 }}
              />
            </View>
          </View>
          <View class="flex-row items-center gap-2">
            <Text class="flex-1 text-xs tabular-nums text-muted-foreground @md:flex-none @md:min-w-20 @md:text-center" accessibilityLiveRegion="polite">
              {matches()}
            </Text>
            <Tool label="Previous match" name="Previous" disabled={result().count === 0} onPress={() => patch.findPrevious()} />
            <Tool label="Next match" name="Next" disabled={result().count === 0} onPress={next} />
          </View>
        </View>
        <DiffView
          patch={PATCH}
          ref={(view) => {
            patch = view;
            view.collapseFile("src/tree.rs");
          }}
          search={{ query: query() }}
          onSearchChange={({ result: value }) => result.set(value)}
          onStatsChange={counted}
          layout={layout()}
          styles={{ ...diffViewStyles(), wordAdded: undefined, wordDeleted: undefined }}
          indicators="classic"
          renderSeparator={(sep) => (
            <View class="flex-1 flex-row items-center gap-2 bg-muted px-3">
              <Text class="font-mono text-[11px] text-muted-foreground">{sep.header ? `@@ ${sep.header.trim()}` : `${sep.lines} lines`}</Text>
            </View>
          )}
          onLineNumberPress={({ line }) => last.set(`Comment on ${line.side} line ${line.line + 1}`)}
          class="shrink"
        />
      </>
    );
  }

  return (
    <View class="flex-1 gap-3 bg-background p-4">
      <View class="flex-row flex-wrap items-center gap-3">
        <View>
          <Segmented
            options={[
              { value: "texts", label: "Texts" },
              { value: "long", label: "Long lines" },
              { value: "patch", label: "Patch" },
            ]}
            value={source()}
            onChange={(value) => source.set(value)}
            size="small"
          />
        </View>
        <View>
          <Segmented
            options={[
              { value: "split", label: "Split" },
              { value: "unified", label: "Unified" },
            ]}
            value={layout()}
            onChange={(value) => layout.set(value)}
            size="small"
          />
        </View>
      </View>

      <If when={source() === "texts"}>
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="text-xs tabular-nums text-muted-foreground">
            <Text style={{ color: colors.up }}>{`+${stats().added}`}</Text>
            {" "}
            <Text style={{ color: colors.down }}>{`−${stats().deleted}`}</Text>
            {` · ${stats().hunks === 0 ? "No changes" : `Change ${current() + 1} of ${stats().hunks}`}`}
          </Text>
          <View class="flex-1" />
          <Tool label="Previous change" name="↑" disabled={current() <= 0} onPress={() => go(current() - 1)} />
          <Tool label="Next change" name="↓" disabled={current() >= stats().hunks - 1} onPress={() => go(current() + 1)} />
          <Tool label="Expand all" name="Expand" onPress={() => diff?.expandAll()} />
          <Tool label="Collapse all" name="Collapse" onPress={() => diff?.collapseAll()} />
          <Tool
            label="Reset"
            name="Reset"
            onPress={() => {
              oldValue.set(OLD);
              newValue.set(NEW);
              last.set("Reset");
            }}
          />
        </View>
      </If>

      {/* As tall as the room, but no taller than the diff's rows (20 points each, and its border), so a short diff
          leaves no empty frame under its last line: a texts' diff split pairs its deleted lines with its added ones
          (as many rows as the longer text), unified lists both (its new lines and the deleted ones). The patch
          takes its height from the find bar and the rows of its open files. */}
      <View
        class={`${source() === "patch" ? "@container shrink" : "flex-1"} overflow-hidden rounded-lg border border-border bg-card`}
        style={terminal || source() === "patch" ? undefined : { maxHeight: 2 + 20 * fontScale() * (source() === "long" ? lineCount(LONG_NEW) : layout() === "split" ? Math.max(lineCount(oldValue()), lineCount(newValue())) : lineCount(newValue()) + stats().deleted) }}
      >
        {() =>
          source() === "long" ? (
            <DiffView oldValue={LONG_OLD} newValue={LONG_NEW} language="util.ts" layout={layout()} styles={diffViewStyles()} onStatsChange={counted} expandAll class="flex-1" />
          ) : source() === "texts" ? (
            <DiffView
              ref={(r) => (diff = r)}
              onStatsChange={counted}
              oldValue={oldValue()}
              newValue={newValue()}
              language="tsx"
              layout={layout()}
              styles={diffViewStyles()}
              renderHunkActions={(hunk) => (
                <DiffHunkActions
                  index={hunk.index}
                  iconOnly={!desktop()}
                  tone={diffHunkTone(hunk, layout())}
                  onRevert={() => diff?.revertHunk(hunk.index)}
                  onKeep={() => diff?.acceptHunk(hunk.index)}
                />
              )}
              onChange={({ change }) => {
                oldValue.set(change.oldValue);
                newValue.set(change.newValue);
                last.set("Changed");
              }}
              onLineNumberPress={({ line }) => last.set(`Comment on ${line.side} line ${line.line + 1}`)}
              class="flex-1"
            />
          ) : (
            <Patch />
          )
        }
      </View>

      <If when={source() === "long"}>
        <Text class="text-xs text-muted-foreground">{`Text size ${fontScale().toFixed(2)}× · raise the system text size: every line stays on its own row`}</Text>
      </If>

      {/* What the last action did; nothing until there is one. */}
      <If when={last()}>
        <Text class="text-xs text-muted-foreground">{last()}</Text>
      </If>
    </View>
  );
}
