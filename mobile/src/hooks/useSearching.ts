import { useEffect, useState } from "react";

const SEARCH_TIME = 6000;

/** Devices need a moment to answer after the app was opened. Until then, nobody knows whether they are there. */
export function useSearching() {
  const [searching, setSearching] = useState(true);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const begin = () => {
      clearTimeout(timer);
      setSearching(true);
      if (!document.hidden) timer = setTimeout(() => setSearching(false), SEARCH_TIME);
    };
    begin();
    document.addEventListener("visibilitychange", begin);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", begin);
    };
  }, []);
  return searching;
}
