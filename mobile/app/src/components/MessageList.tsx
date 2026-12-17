import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, TerminalSquare, User, Sparkles } from "lucide-react";
import type { SessionMessage } from "@/lib/api/types";
import { Markdown } from "./Markdown";

type Item =
  | { kind: "single"; message: SessionMessage }
  | { kind: "toolGroup"; messages: SessionMessage[]; key: string };

/** group consecutive tool messages so they collapse into one summary row */
export function groupMessages(messages: SessionMessage[]): Item[] {
  const items: Item[] = [];
  let pendingTools: SessionMessage[] = [];
  const flush = () => {
    if (pendingTools.length === 1) items.push({ kind: "single", message: pendingTools[0] });
    else if (pendingTools.length > 1)
      items.push({ kind: "toolGroup", messages: [...pendingTools], key: pendingTools[0].id });
    pendingTools = [];
  };
  for (const m of messages) {
    if (m.role === "tool") pendingTools.push(m);
    else {
      flush();
      items.push({ kind: "single", message: m });
    }
  }
  flush();
  return items;
}

function ToolRow({ message }: { message: SessionMessage }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="border-l-2 pl-2.5 py-0.5" style={{ borderColor: "var(--rd-line)" }}>
      <button className="flex items-center gap-1.5 text-[13px] text-rd-muted w-full text-left py-1" onClick={() => setOpen(!open)}>
        <ChevronRight size={14} className="flex-none transition-transform" style={{ transform: open ? "rotate(90deg)" : undefined }} />
        <TerminalSquare size={13} className="flex-none" />
        <span className="truncate font-mono text-xs">{message.toolSummary ?? "tool"}</span>
      </button>
      {open && (
        <div className="mt-1 mb-1.5 text-[13px] text-rd-muted">
          <Markdown source={"```\n" + message.content + "\n```"} />
        </div>
      )}
    </div>
  );
}

function ToolGroup({ messages }: { messages: SessionMessage[] }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <div className="border-l-2 pl-2.5 py-0.5" style={{ borderColor: "var(--rd-line)" }}>
      <button className="flex items-center gap-1.5 text-[13px] text-rd-muted w-full text-left py-1" onClick={() => setOpen(!open)}>
        <ChevronRight size={14} className="flex-none transition-transform" style={{ transform: open ? "rotate(90deg)" : undefined }} />
        <TerminalSquare size={13} className="flex-none" />
        <span>{t("detail.toolCallsCollapsed", { count: messages.length })}</span>
      </button>
      {open && (
        <div className="flex flex-col gap-1 mt-1 mb-1.5">
          {messages.map((m) => (
            <ToolRow key={m.id} message={m} />
          ))}
        </div>
      )}
    </div>
  );
}

function Bubble({ message }: { message: SessionMessage }) {
  if (message.role === "tool") return <ToolRow message={message} />;
  const isUser = message.role === "user";
  return (
    <div className={`flex gap-2.5 ${isUser ? "flex-row-reverse" : ""}`}>
      <div
        className="w-7 h-7 rounded-full flex-none flex items-center justify-center mt-0.5"
        style={{
          background: isUser ? "var(--rd-raised)" : "var(--rd-soft)",
          color: isUser ? "var(--rd-muted)" : "var(--rd-teal)",
        }}
      >
        {isUser ? <User size={14} /> : <Sparkles size={14} />}
      </div>
      <div
        className={`min-w-0 max-w-[85%] px-3.5 py-2.5 rounded-2xl ${
          isUser ? "rounded-tr-sm" : "rounded-tl-sm"
        }`}
        style={{
          background: isUser ? "var(--rd-raised)" : "var(--rd-surface)",
          boxShadow: isUser ? "none" : "var(--rd-card-edge)",
        }}
      >
        <Markdown source={message.content} />
      </div>
    </div>
  );
}

export function MessageItems({ messages }: { messages: SessionMessage[] }) {
  const items = groupMessages(messages);
  return (
    <div className="flex flex-col gap-3.5">
      {items.map((item) =>
        item.kind === "single" ? (
          <Bubble key={item.message.id} message={item.message} />
        ) : (
          <ToolGroup key={item.key} messages={item.messages} />
        ),
      )}
    </div>
  );
}
