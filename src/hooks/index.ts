import { useCallback, useEffect, useRef, useState } from "react";

/**
 * Polls an async producer on an interval, keeping the UI responsive.
 * Pauses while the window is hidden so a minimised dashboard costs nothing.
 */
export function usePolling<T>(
  producer: () => Promise<T>,
  intervalMs: number,
  deps: unknown[] = [],
): { data: T | null; error: string | null; loading: boolean; refresh: () => void; lastUpdated: Date | null } {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [lastUpdated, setLastUpdated] = useState<Date | null>(null);
  const producerRef = useRef(producer);
  producerRef.current = producer;
  const mounted = useRef(true);

  // eslint-disable-next-line react-hooks/exhaustive-deps
  const run = useCallback(async () => {
    try {
      const result = await producerRef.current();
      if (!mounted.current) return;
      setData(result);
      setError(null);
      setLastUpdated(new Date());
    } catch (e) {
      if (!mounted.current) return;
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (mounted.current) setLoading(false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  useEffect(() => {
    mounted.current = true;
    run();
    let timer: number | undefined;
    const tick = () => {
      if (typeof document === "undefined" || !document.hidden) {
        run();
      }
      timer = window.setTimeout(tick, Math.max(1000, intervalMs));
    };
    timer = window.setTimeout(tick, Math.max(1000, intervalMs));
    const onVisible = () => {
      if (!document.hidden) run();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      mounted.current = false;
      if (timer) window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [run, intervalMs]);

  return { data, error, loading, refresh: run, lastUpdated };
}

/** A clock that ticks once per second, used for live countdowns. */
export function useNow(tickMs = 1000): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const t = window.setInterval(() => setNow(new Date()), tickMs);
    return () => window.clearInterval(t);
  }, [tickMs]);
  return now;
}

export type ThemePreference = "light" | "dark" | "system";

/** Applies the theme class to <html> and remembers the preference. */
export function useTheme(preference: ThemePreference) {
  useEffect(() => {
    const apply = () => {
      const dark =
        preference === "dark" ||
        (preference === "system" &&
          typeof window !== "undefined" &&
          window.matchMedia("(prefers-color-scheme: dark)").matches);
      document.documentElement.classList.toggle("dark", dark);
    };
    apply();
    try {
      localStorage.setItem("aim.theme", preference);
    } catch {
      /* storage unavailable — theme still applies for this session */
    }
    if (preference === "system" && window.matchMedia) {
      const mq = window.matchMedia("(prefers-color-scheme: dark)");
      mq.addEventListener("change", apply);
      return () => mq.removeEventListener("change", apply);
    }
    return undefined;
  }, [preference]);
}

/** Simple async action helper with pending + error state. */
export function useAction<A extends unknown[], R>(action: (...args: A) => Promise<R>) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(
    async (...args: A): Promise<R | undefined> => {
      setPending(true);
      setError(null);
      try {
        return await action(...args);
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        return undefined;
      } finally {
        setPending(false);
      }
    },
    [action],
  );
  return { run, pending, error };
}

/** Remembers a value in localStorage (view state only, never usage data). */
export function useLocalState<T>(key: string, initial: T): [T, (v: T) => void] {
  const [value, setValue] = useState<T>(() => {
    try {
      const raw = localStorage.getItem(key);
      return raw ? (JSON.parse(raw) as T) : initial;
    } catch {
      return initial;
    }
  });
  const set = useCallback(
    (v: T) => {
      setValue(v);
      try {
        localStorage.setItem(key, JSON.stringify(v));
      } catch {
        /* ignore */
      }
    },
    [key],
  );
  return [value, set];
}
