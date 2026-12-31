import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { Details, RichEditor, StarterKit, TextView, createRichEditor } from "nsh/base";

const initialMarkdown = "<details>\n<summary>Build logs</summary>\n\n- Build succeeded\n- Tests passed\n\n</details>\n";

function ReimportedView(props: { markdown: string }) {
  const editor = createRichEditor({
    extensions: [StarterKit, Details],
    content: props.markdown,
    format: "markdown",
  });
  return <RichEditor editor={editor} testID="reimported-editor" class="h-40 text-foreground" />;
}

function App() {
  const editor = createRichEditor({
    extensions: [StarterKit, Details],
    content: initialMarkdown,
    format: "markdown",
  });
  const mode = signal<"editor" | "reimported" | "preview">("editor");
  const exported = signal("");
  const summary = signal("");

  const exportMarkdown = () => {
    const md = editor.getMarkdown();
    exported.set(md);
    const head = md.split("\n")[0] ?? "";
    const hasBody = md.includes("- Build succeeded") && md.includes("- Tests passed");
    summary.set(`md head=${head} body=${hasBody}`);
  };

  return (
    <View class="flex-1 pt-10 px-4 gap-2 bg-background">
      <View class="flex-row gap-2">
        <View onPress={exportMarkdown}>
          <Text>Export</Text>
        </View>
        <View onPress={() => mode.set("editor")}>
          <Text>Editor</Text>
        </View>
        <View
          onPress={() => {
            exportMarkdown();
            mode.set("reimported");
          }}
        >
          <Text>Reimported</Text>
        </View>
        <View
          onPress={() => {
            exportMarkdown();
            mode.set("preview");
          }}
        >
          <Text>Preview</Text>
        </View>
      </View>
      <Text testID="summary">{summary()}</Text>
      {() => {
        const current = mode();
        if (current === "reimported") {
          return <ReimportedView markdown={exported()} />;
        }
        if (current === "preview") {
          return <TextView markdown={exported()} />;
        }
        return <RichEditor editor={editor} testID="editor" class="h-40 text-foreground" />;
      }}
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
