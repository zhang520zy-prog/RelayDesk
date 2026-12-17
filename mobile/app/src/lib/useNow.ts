import { useEffect, useState } from "react";

/** ticking clock for relative timestamps — re-renders every `interval` ms */
export function useNow(interval = 30000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), interval);
    return () => clearInterval(t);
  }, [interval]);
  return now;
}
