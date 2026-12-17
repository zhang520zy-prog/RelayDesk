import { useEffect } from "react";
import { BrowserRouter, Navigate, Route, Routes, useNavigate } from "react-router-dom";
import { authStore, checkAuth, markUnpaired } from "./lib/auth";
import { onGlobalApiError } from "./lib/api";
import { useStore } from "./lib/store";
import { connectionStore, markFatal, setHostName } from "./lib/connection";
import { refreshSessions } from "./lib/data";
import { startEventStream } from "./lib/events";
import { transport } from "./lib/api";
import SessionListPage from "./pages/SessionListPage";
import SessionDetailPage from "./pages/SessionDetailPage";
import PairPage from "./pages/PairPage";
import SettingsPage from "./pages/SettingsPage";
import { FeatureDisabledPage, ClientTooOldPage } from "./pages/FatalPages";

function useGlobalErrorRouting() {
  const navigate = useNavigate();
  useEffect(() => {
    return onGlobalApiError((err) => {
      if (err.isAuth) {
        markUnpaired();
        markFatal("unauthorized");
        navigate("/pair", { replace: true });
      } else if (err.isClientTooOld) {
        markFatal("client_too_old");
      } else if (err.isFeatureDisabled) {
        markFatal("feature_disabled");
      }
    });
  }, [navigate]);
}

function Boot() {
  const auth = useStore(authStore);
  const conn = useStore(connectionStore);
  useGlobalErrorRouting();

  useEffect(() => {
    void checkAuth();
    void transport.meta().then((m) => setHostName(m.hostName)).catch(() => undefined);
  }, []);

  useEffect(() => {
    if (auth.phase === "ready") {
      void refreshSessions();
      startEventStream();
    }
  }, [auth.phase]);

  useEffect(() => {
    if (import.meta.env.PROD && "serviceWorker" in navigator) {
      navigator.serviceWorker.register("/sw.js").catch(() => undefined);
    }
  }, []);

  if (conn.phase === "feature_disabled") return <FeatureDisabledPage />;
  if (conn.phase === "client_too_old") return <ClientTooOldPage />;

  if (auth.phase === "checking") {
    return (
      <div className="flex flex-1 items-center justify-center min-h-dvh text-rd-muted">
        <div className="rdm-spinner" />
      </div>
    );
  }

  if (auth.phase === "unpaired") {
    return (
      <Routes>
        <Route path="/pair" element={<PairPage />} />
        <Route path="*" element={<Navigate to="/pair" replace />} />
      </Routes>
    );
  }

  return (
    <Routes>
      <Route path="/" element={<SessionListPage />} />
      <Route path="/s/:sid" element={<SessionDetailPage />} />
      <Route path="/settings" element={<SettingsPage />} />
      <Route path="/pair" element={<PairPage />} />
      <Route path="*" element={<Navigate to="/" replace />} />
    </Routes>
  );
}

export default function App() {
  return (
    <BrowserRouter>
      <Boot />
    </BrowserRouter>
  );
}
