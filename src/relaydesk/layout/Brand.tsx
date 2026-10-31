import mark from "../assets/relaydesk-mark.png";
export function Brand({ compact = false }: { compact?: boolean }) {
  return (
    <div className="rd-brand">
      {/* logo 拆件:同图叠底 + clip-path 局部层,行星/尾迹分区动画(motion.css) */}
      <span className="rd-mark" aria-hidden="true">
        <img src={mark} alt="" />
        <img className="rd-mark__planet" src={mark} alt="" />
        <img className="rd-mark__trail" src={mark} alt="" />
        <i className="rd-mark__sheen" />
      </span>
      {!compact && <span>RelayDesk</span>}
    </div>
  );
}
