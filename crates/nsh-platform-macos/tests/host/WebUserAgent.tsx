// A page that reports `navigator.userAgent` across fresh, spare-adopted,
// custom `userAgent`, and restored default web views (`WebUserAgent.test.tsx`).
import { mount, signal, Text, View, WebView } from "nsh";
import { Button } from "nsh/base";

const SAFARI_TOKEN = /Version\/\d+(?:\.\d+)* Safari\/605\.1\.15/;

function pageHtml(tag: number): string {
  return `<p>UA ${tag}</p><script>window.nsh.postMessage(navigator.userAgent);</script>`;
}

function App() {
  const mountKey = signal(1);
  const revision = signal(1);
  const custom = signal<string | undefined>(undefined);
  const summary = signal("");
  let reportStep = 1;

  const mountStep = (next: number, ua: string | undefined) => {
    reportStep = next;
    summary.set("");
    custom.set(ua);
    revision.set(next);
    mountKey.set(next);
  };

  const restoreOnSameView = () => {
    reportStep = 4;
    summary.set("");
    custom.set(undefined);
    revision.set(4);
  };

  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <Button onPress={() => mountStep(2, undefined)} style={{ minHeight: 44 }}>
        <Text>Spare default</Text>
      </Button>
      <Button onPress={() => mountStep(3, "NshCustomAgent/1.0")} style={{ minHeight: 44 }}>
        <Text>Custom agent</Text>
      </Button>
      <Button onPress={restoreOnSameView} style={{ minHeight: 44 }}>
        <Text>Restore default</Text>
      </Button>
      <Text>{summary()}</Text>
      {[mountKey()].map(() => (
        <WebView
          html={pageHtml(revision())}
          userAgent={custom()}
          onMessage={({ data }) =>
            summary.set(
              `Step ${reportStep}: ${SAFARI_TOKEN.test(data) ? "safari" : data}`,
            )
          }
          style={{ width: 200, height: 80 }}
        />
      ))}
    </View>
  );
}

mount(App);
