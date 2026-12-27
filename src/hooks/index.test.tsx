import { describe, it, expect, afterEach, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { usePolling } from "./index";

afterEach(cleanup);

/** A promise whose resolution is controlled by the test. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("usePolling race guard", () => {
  it("ignores a slow older response that arrives after a newer one", async () => {
    const pending: Array<ReturnType<typeof deferred<string>>> = [];
    const producer = () => {
      const d = deferred<string>();
      pending.push(d);
      return d.promise;
    };

    const { result, rerender } = renderHook(
      ({ deps }: { deps: unknown[] }) => usePolling(producer, 600_000, deps),
      { initialProps: { deps: [1] } },
    );

    await waitFor(() => expect(pending.length).toBe(1));

    // Simulate changing a filter/range: a second, newer request starts.
    rerender({ deps: [2] });
    await waitFor(() => expect(pending.length).toBe(2));

    // The newer request finishes first.
    await act(async () => {
      pending[1].resolve("new range");
    });
    await waitFor(() => expect(result.current.data).toBe("new range"));

    // The older request for the previous range finishes late and must not
    // overwrite the newer result.
    await act(async () => {
      pending[0].resolve("old range");
    });
    expect(result.current.data).toBe("new range");
    expect(result.current.error).toBeNull();
  });

  it("keeps existing data visible while a refresh is in flight", async () => {
    const pending: Array<ReturnType<typeof deferred<string>>> = [];
    const producer = () => {
      const d = deferred<string>();
      pending.push(d);
      return d.promise;
    };

    const { result } = renderHook(() => usePolling(producer, 600_000, []));
    await waitFor(() => expect(pending.length).toBe(1));
    await act(async () => {
      pending[0].resolve("first");
    });
    await waitFor(() => expect(result.current.data).toBe("first"));
    expect(result.current.loading).toBe(false);

    // Start a manual refresh; the previous data stays on screen.
    act(() => {
      result.current.refresh();
    });
    await waitFor(() => expect(pending.length).toBe(2));
    expect(result.current.data).toBe("first");

    await act(async () => {
      pending[1].resolve("second");
    });
    await waitFor(() => expect(result.current.data).toBe("second"));
  });

  it("still applies responses when every request takes longer than the polling interval", async () => {
    vi.useFakeTimers();
    try {
      const pending: Array<ReturnType<typeof deferred<string>>> = [];
      const producer = () => {
        const d = deferred<string>();
        pending.push(d);
        return d.promise;
      };

      // Minimum interval is 1s; every response remains unresolved past it.
      const { result } = renderHook(() => usePolling(producer, 1000, []));
      expect(pending.length).toBe(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(pending.length).toBe(2);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(pending.length).toBe(3);

      // Nothing has settled yet: loading stays true and data is still empty.
      expect(result.current.data).toBeNull();
      expect(result.current.loading).toBe(true);

      // The first slow response arrives after two newer requests started; it
      // is the newest settled response for this generation, so it applies and
      // loading becomes false.
      await act(async () => {
        pending[0].resolve("one");
      });
      expect(result.current.data).toBe("one");
      expect(result.current.loading).toBe(false);

      // The newest request settles next and becomes the applied value.
      await act(async () => {
        pending[2].resolve("three");
      });
      expect(result.current.data).toBe("three");

      // The middle request settles last: it is older than the last applied
      // response, so it must not overwrite it.
      await act(async () => {
        pending[1].resolve("two");
      });
      expect(result.current.data).toBe("three");
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not apply a stale error from an older request", async () => {
    const pending: Array<ReturnType<typeof deferred<string>>> = [];
    const producer = () => {
      const d = deferred<string>();
      pending.push(d);
      return d.promise;
    };

    const { result, rerender } = renderHook(
      ({ deps }: { deps: unknown[] }) => usePolling(producer, 600_000, deps),
      { initialProps: { deps: [1] } },
    );
    await waitFor(() => expect(pending.length).toBe(1));
    rerender({ deps: [2] });
    await waitFor(() => expect(pending.length).toBe(2));

    await act(async () => {
      pending[1].resolve("ok");
    });
    await waitFor(() => expect(result.current.data).toBe("ok"));

    await act(async () => {
      pending[0].reject(new Error("stale failure"));
    });
    expect(result.current.data).toBe("ok");
    expect(result.current.error).toBeNull();
  });
});
