import { useCallback, useEffect, useRef, useState } from "react";
import { getHouse, type House } from "./api/house";
import { errorText } from "./live";

const POLL_MS = 3_000;
/** Lamps have usually reported their new look by then. */
const SETTLE_MS = 700;

/** The house mode and scenes, kept up to date while mounted. */
export function useHouse() {
  const [house, setHouse] = useState<House | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Counts requests, so that a slow answer can't undo a newer one. */
  const latest = useRef(0);

  const refresh = useCallback(async () => {
    const mine = ++latest.current;
    try {
      const next = await getHouse();
      if (mine !== latest.current) return;
      setHouse(next);
      setError(null);
    } catch (e) {
      if (mine === latest.current) setError(errorText(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => {
      clearInterval(timer);
      latest.current = -1;
    };
  }, [refresh]);

  /** Do something that answers with the house as it is afterwards. */
  const act = useCallback(
    async (action: () => Promise<House>) => {
      const next = await action();
      latest.current++;
      setHouse(next);
      setTimeout(() => void refresh(), SETTLE_MS);
    },
    [refresh],
  );

  return { house, error, refresh, act };
}
