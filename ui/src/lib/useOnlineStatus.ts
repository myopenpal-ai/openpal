import { useEffect, useState } from "react";

/** Whether the browser currently believes it is online.
 *
 * The catalog is embedded in the app, so browsing and its details work
 * offline; only the actual download needs a connection. The Catalog page
 * uses this to say so up front and to leave its download buttons disabled,
 * rather than letting every click fail one at a time. Fails open (`true`)
 * where `navigator` is unavailable, which is the harmless direction here.
 */
export function useOnlineStatus(): boolean {
  const [online, setOnline] = useState(() =>
    typeof navigator === "undefined" ? true : navigator.onLine,
  );

  useEffect(() => {
    const goOnline = () => setOnline(true);
    const goOffline = () => setOnline(false);
    window.addEventListener("online", goOnline);
    window.addEventListener("offline", goOffline);
    return () => {
      window.removeEventListener("online", goOnline);
      window.removeEventListener("offline", goOffline);
    };
  }, []);

  return online;
}
