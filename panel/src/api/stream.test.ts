import { openStream } from "./stream";

class FakeSocket {
  static all: FakeSocket[] = [];
  onopen?: () => void;
  onclose?: () => void;
  onerror?: () => void;
  constructor(readonly url: string) {
    FakeSocket.all.push(this);
  }
  close() {}
}

describe("openStream", () => {
  beforeEach(() => {
    FakeSocket.all = [];
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("reconnects once per failure, with a fresh token", async () => {
    let n = 0;
    const client = openStream("device.>", async () => `t${++n}`);
    await vi.advanceTimersByTimeAsync(0);
    expect(FakeSocket.all.map((s) => s.url)).toEqual([expect.stringContaining("&token=t1")]);

    FakeSocket.all[0].onerror?.();
    FakeSocket.all[0].onclose?.();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(FakeSocket.all).toHaveLength(2);
    expect(FakeSocket.all[1].url).toContain("&token=t2");
    client.close();
  });
});
