import mark from "../assets/relaydesk-mark.png";
export function Brand({ compact = false }: { compact?: boolean }) {
  return (
    <div className="rd-brand">
      <span className="rd-mark" aria-hidden="true">
        <img src={mark} alt="" />
      </span>
      {!compact && <span>RelayDesk</span>}
    </div>
  );
}
