import { computeBoardLayout, type BoardLayout } from './flowExplorerLayout';
import { renderFlowRichText } from './flowMath';
import type {
  FlowBoard,
  FlowExplorerSpec,
  FlowMiniWidget,
  FlowNodeDetail,
  FlowNote,
} from './flowExplorerTypes';

function escapeHtmlAttr(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

function safeInlineJson(value: unknown): string {
  return JSON.stringify(value)
    .replaceAll('<', '\\u003c')
    .replaceAll('>', '\\u003e')
    .replaceAll('&', '\\u0026')
    .replaceAll('\u2028', '\\u2028')
    .replaceAll('\u2029', '\\u2029');
}

const m = (text: string): string => renderFlowRichText(text, 'mathml');
const mOpt = (text?: string): string | undefined => (text ? m(text) : text);

function renderNoteMath(note: FlowNote): FlowNote {
  return {
    ...note,
    title: m(note.title),
    body: m(note.body),
    highlight: mOpt(note.highlight),
    bullets: note.bullets?.map(m),
  };
}

function renderWidgetMath(widget: FlowMiniWidget): FlowMiniWidget {
  if (widget.kind === 'quiz') {
    return {
      ...widget,
      heading: m(widget.heading),
      prompt: m(widget.prompt),
      options: widget.options.map((opt) => ({
        ...opt,
        label: m(opt.label),
        explanation: m(opt.explanation),
      })),
    };
  }
  if (widget.kind === 'stepper') {
    return {
      ...widget,
      heading: m(widget.heading),
      lead: m(widget.lead),
      steps: widget.steps.map((st) => ({
        ...st,
        title: m(st.title),
        description: m(st.description),
      })),
    };
  }
  return {
    ...widget,
    heading: m(widget.heading),
    lead: m(widget.lead),
    footnote: mOpt(widget.footnote),
  };
}

/**
 * Pre-render all user-visible text fields in FlowExplorerSpec into safe HTML
 * containing native `<math>` MathML (non-math segments are HTML-escaped).
 */
function preRenderSpecForOfflineHtml(spec: FlowExplorerSpec): FlowExplorerSpec {
  const boards: Record<string, FlowBoard> = {};
  for (const [id, board] of Object.entries(spec.boards)) {
    boards[id] = {
      ...board,
      title: m(board.title),
      subtitle: m(board.subtitle),
      traceTitle: mOpt(board.traceTitle),
      traceBadge: mOpt(board.traceBadge),
      startCard: board.startCard
        ? {
            ...board.startCard,
            title: m(board.startCard.title),
            summary: m(board.startCard.summary),
          }
        : undefined,
      sections: board.sections.map((s) => ({ ...s, title: m(s.title) })),
      nodes: board.nodes.map((n) => ({
        ...n,
        title: m(n.title),
        subtitle: mOpt(n.subtitle),
        summary: m(n.summary),
        statusLabel: mOpt(n.statusLabel),
        badge: n.badge ? { ...n.badge, label: m(n.badge.label) } : undefined,
      })),
      edges: board.edges.map((e) => ({ ...e, label: mOpt(e.label) })),
      traceNotes: board.traceNotes?.map(renderNoteMath),
      notes: board.notes?.map(renderNoteMath),
    };
  }

  const details: Record<string, FlowNodeDetail> = {};
  for (const [id, d] of Object.entries(spec.details)) {
    details[id] = {
      ...d,
      title: m(d.title),
      subtitle: mOpt(d.subtitle),
      oneLiner: m(d.oneLiner),
      statusLabel: mOpt(d.statusLabel),
      badge: d.badge ? { ...d.badge, label: m(d.badge.label) } : undefined,
      io: d.io
        ? {
            inputTitle: m(d.io.inputTitle),
            inputSub: m(d.io.inputSub),
            outputTitle: m(d.io.outputTitle),
            outputSub: m(d.io.outputSub),
          }
        : undefined,
      rows: d.rows.map((r) => ({ label: m(r.label), value: m(r.value) })),
      compareTable: d.compareTable
        ? {
            title: m(d.compareTable.title),
            headers: d.compareTable.headers.map(m),
            rows: d.compareTable.rows.map((row) => row.map(m)),
          }
        : undefined,
      analogy: mOpt(d.analogy),
      numericExample: d.numericExample
        ? {
            ...d.numericExample,
            title: mOpt(d.numericExample.title),
            body: m(d.numericExample.body),
          }
        : undefined,
      warnings: d.warnings?.map(m),
      deeper: d.deeper?.map(m),
      refs: d.refs.map((ref) => ({
        ...ref,
        location: m(ref.location),
        note: m(ref.note),
      })),
      widgets: d.widgets?.map(renderWidgetMath),
    };
  }

  return {
    ...spec,
    paperTitle: m(spec.paperTitle),
    paperMeta: m(spec.paperMeta),
    disclaimer: m(spec.disclaimer),
    boards,
    details,
  };
}

const STANDALONE_CSS = `
:root{
  --canvas:#f4f4f1;--dot:#d1d1ca;--ink:#1c1c1a;--ink2:#52524c;--line:#3c3c37;--paper:#ffffff;--hair:#dcdcd4;
  --lift:0 2px 4px rgb(30 30 24/.08),0 8px 20px rgb(30 30 24/.08);
  --band-bg:rgb(255 255 255/.72);
  --primary-c:#d6e8ff;--primary-d:#2962b3;--primary-s:#edf5ff;
  --network-c:#e5dbff;--network-d:#683dcc;--network-s:#f4f0ff;
  --inferred-c:#ffe2be;--inferred-d:#ad5f0d;--inferred-s:#fff5e8;
  --output-c:#ccefd0;--output-d:#26783d;--output-s:#eefaf0;
  --foundation-c:#c6e8eb;--foundation-d:#0e6b78;--foundation-s:#ecf8f9;
  --neutral-c:#eaeae4;--neutral-d:#4b4b45;--neutral-s:#ffffff;
  --note-yellow:#fff1b3;--note-pink:#ffd8e6;--note-gray:#ebebea;--note-blue:#dcecff;
  --danger-bg:#ffd7d0;--danger-d:#b52d1a;--hl:#ffe252;--tab-fg:#ffffff;
  --sans:"Pretendard Variable","Pretendard","Apple SD Gothic Neo","Malgun Gothic","Noto Sans KR",system-ui,sans-serif;
  --mono:ui-monospace,"JetBrains Mono","SF Mono",Menlo,Consolas,monospace;
}
html.dark{
  --canvas:#121216;--dot:#2b2b34;--ink:#f2f2f5;--ink2:#a9a9b5;--line:#a1a1b0;--paper:#1b1b21;--hair:#2e2e38;
  --lift:0 2px 6px rgb(0 0 0/.42),0 10px 26px rgb(0 0 0/.36);
  --band-bg:rgb(27 27 33/.76);
  --primary-c:#1a2c47;--primary-d:#6ea8fe;--primary-s:#142033;
  --network-c:#281f42;--network-d:#a98bfa;--network-s:#1c172e;
  --inferred-c:#382514;--inferred-d:#f3a653;--inferred-s:#261a10;
  --output-c:#173322;--output-d:#5ad482;--output-s:#12241a;
  --foundation-c:#143238;--foundation-d:#52c6d4;--foundation-s:#102327;
  --neutral-c:#23232b;--neutral-d:#9a9aa8;--neutral-s:#191920;
  --note-yellow:#332c14;--note-pink:#3a1f2c;--note-gray:#22222a;--note-blue:#19293f;
  --danger-bg:#3b1c1a;--danger-d:#f47c73;--hl:#5c4b0e;--tab-fg:#111114;
}
*{box-sizing:border-box}
html,body{margin:0;height:100%;overflow:clip}
body{font:15px/1.5 var(--sans);color:var(--ink);background:var(--canvas);word-break:keep-all;overflow-wrap:break-word;-webkit-font-smoothing:antialiased}
button,input{font:inherit;color:inherit}
button{cursor:pointer}
.fe-math{display:inline-flex;align-items:baseline;white-space:nowrap}
.fe-math math{font-family:"STIX Two Math","Cambria Math","Apple Symbols","Latin Modern Math",math;font-size:1.06em;line-height:1.2}
.r-primary{--c:var(--primary-c);--d:var(--primary-d);--s:var(--primary-s)}
.r-network{--c:var(--network-c);--d:var(--network-d);--s:var(--network-s)}
.r-inferred{--c:var(--inferred-c);--d:var(--inferred-d);--s:var(--inferred-s)}
.r-output{--c:var(--output-c);--d:var(--output-d);--s:var(--output-s)}
.r-foundation{--c:var(--foundation-c);--d:var(--foundation-d);--s:var(--foundation-s)}
.r-neutral{--c:var(--neutral-c);--d:var(--neutral-d);--s:var(--neutral-s)}
#view{position:fixed;inset:0;overflow:hidden;touch-action:none;cursor:grab;user-select:none;-webkit-user-select:none;
  background-image:radial-gradient(circle,var(--dot) 1.25px,transparent 1.45px);background-size:24px 24px}
#view.drag{cursor:grabbing}
#world{position:absolute;left:0;top:0;transform-origin:0 0}
#world.anim{transition:transform .3s cubic-bezier(.3,.7,.2,1),opacity .2s linear}
@media(prefers-reduced-motion:reduce){#world.anim{transition:none}}
#wires{position:absolute;left:0;top:0;width:1px;height:1px;overflow:visible;pointer-events:none;z-index:3}
.bar{position:fixed;z-index:15;display:flex;align-items:center;gap:3px;background:var(--paper);border:1px solid var(--hair);border-radius:12px;padding:4px;box-shadow:var(--lift);font-size:13.5px}
.bar button{border:0;background:none;border-radius:7px;min-height:32px;padding:0 10px;white-space:nowrap;font-weight:500}
.bar button:hover:not(:disabled){background:var(--note-gray)}
.bar button:disabled{opacity:.38;cursor:default}
#top{left:14px;top:12px;max-width:calc(100vw - 28px)}
#tools{left:50%;bottom:14px;transform:translateX(-50%);max-width:calc(100vw - 28px);overflow-x:auto}
#crumb{display:flex;align-items:center;min-width:0;overflow-x:auto;scrollbar-width:none}
#crumb span{color:var(--ink2);padding:0 2px}
#crumb [aria-current]{font-weight:700}
.sep{width:1px;height:18px;background:var(--hair);margin:0 3px;flex-shrink:0}
#pct{min-width:52px;font-variant-numeric:tabular-nums}
#toc{position:fixed;z-index:20;right:14px;top:12px;bottom:14px;width:280px;max-width:calc(100vw - 28px);background:var(--paper);border:1px solid var(--hair);border-radius:12px;box-shadow:var(--lift);padding:12px;overflow:auto}
#toc[hidden]{display:none}
#toc header{display:flex;justify-content:space-between;align-items:center;font-weight:700;padding-bottom:8px;border-bottom:1px solid var(--hair);margin-bottom:6px}
#toc button{display:block;width:100%;text-align:left;border:0;background:none;border-radius:7px;padding:6px 10px;font-size:13.5px}
#toc header button{width:auto;padding:3px 8px}
#toc button:hover{background:var(--note-gray)}
#toc button.l1{font-weight:700;margin-top:6px;background:var(--c,var(--note-gray))}
#toc button.l2{padding-left:20px;font-size:12.5px;color:var(--ink2)}
#toc button.on{box-shadow:inset 0 0 0 2px var(--ink);color:var(--ink);font-weight:700}
.abs{position:absolute}
.ttl h1{margin:0 0 6px;font-size:36px;line-height:1.22;letter-spacing:-.02em}
.ttl p{margin:0;font-size:18px;color:var(--ink2);max-width:980px}
.sec{position:absolute;background:var(--s);border:2px solid var(--d);border-radius:14px}
.sec.dashed{border-style:dashed}
.sec>b{position:absolute;left:-2px;top:-34px;z-index:4;background:var(--d);color:var(--tab-fg);font-size:14.5px;padding:3px 13px;border-radius:8px;white-space:nowrap;box-shadow:0 0 0 3px var(--canvas)}
.node{position:absolute;z-index:2;display:flex;flex-direction:column;gap:5px;text-align:left;background:var(--c);border:2px solid var(--d);border-radius:14px;padding:14px 16px;line-height:1.44}
.node.dashed{border-style:dashed;background:var(--paper)}
.node:hover{box-shadow:0 0 0 4px var(--c),var(--lift)}
.node .t{font-size:19px;font-weight:700;padding-right:24px;line-height:1.28}
.node.big .t{font-size:24px}
.node .m{font-size:13px;color:var(--ink2);line-height:1.5;overflow-wrap:anywhere}
.node .x{font-size:15px}
.node.big .x{font-size:16.5px}
.node .go{position:absolute;right:12px;top:13px;width:18px;height:18px;color:var(--d)}
.pic{width:100%;height:112px;margin:4px 0}
.foot{display:flex;flex-wrap:wrap;gap:6px;margin-top:auto;padding-top:4px}
.st{display:inline-flex;align-items:center;font-size:12.5px;border:1.5px solid var(--line);border-radius:6px;padding:2px 7px;background:var(--paper);white-space:nowrap}
.st.inferred,.st.missing{border-style:dashed}
.st.inferred{background:var(--inferred-s);border-color:var(--inferred-d)}
.st.missing{background:var(--danger-bg);border-color:var(--danger-d)}
.bg{display:inline-flex;font-family:var(--mono);font-size:12px;background:var(--paper);border:1.5px solid var(--d);border-left-width:7px;border-radius:6px;padding:2px 7px}
.lab{position:absolute;z-index:5;transform:translate(-50%,-50%);background:var(--paper);border:1px solid var(--hair);border-radius:7px;padding:3px 9px;font-size:13px;white-space:nowrap;pointer-events:none;box-shadow:0 1px 2px rgb(0 0 0/.06)}
.tband{position:absolute;background:var(--band-bg);border:1px solid var(--hair);border-radius:16px}
.thead{display:flex;align-items:center;gap:10px;padding:13px 22px 0;font-size:14px;font-weight:700;color:var(--ink)}
.tpill{display:inline-flex;align-items:center;border-radius:9999px;background:var(--note-gray);color:var(--ink2);font-size:11.5px;font-weight:500;padding:2px 9px}
.tcard{position:absolute;z-index:2;display:flex;flex-direction:column;gap:8px;background:var(--paper);border:1px solid var(--hair);border-top:3.5px solid var(--d);border-radius:11px;padding:12px 14px 13px;font-size:13.5px;line-height:1.5}
.tcard.dashed{border-style:dashed;border-color:var(--danger-d);border-top-width:3.5px;border-top-style:dashed}
.tcard-h{display:flex;align-items:center;gap:8px}
.tstep{display:inline-flex;align-items:center;justify-content:center;min-width:24px;height:22px;padding:0 6px;border-radius:6px;background:var(--c);color:var(--d);font-family:var(--mono);font-size:11.5px;font-weight:700}
.tcard h3{margin:0;font-size:14.5px;font-weight:700;color:var(--ink)}
.thl{background:var(--s);border:1px solid var(--hair);border-radius:8px;padding:6px 10px;font-size:13.5px;color:var(--ink);overflow-x:auto}
.tcard p{margin:0;color:var(--ink2);font-size:13px;line-height:1.48}
.lcard{position:absolute;display:flex;align-items:baseline;gap:12px;background:var(--paper);border:1px solid var(--hair);border-radius:10px;padding:12px 16px;font-size:13px;line-height:1.5;color:var(--ink2)}
.lcard h3{margin:0;flex-shrink:0;font-size:13px;font-weight:700;color:var(--ink);padding:2px 8px;border-radius:6px;background:var(--note-gray)}
.lcard p{margin:0}
.note{background:var(--note-yellow);padding:14px 16px;border:1px solid var(--hair);border-radius:10px;font-size:14px;line-height:1.56}
.note h3{margin:0 0 6px;font-size:15px}
.note p{margin:0}.note p+p{margin-top:6px}
.note.pink{background:var(--note-pink)}.note.gray{background:var(--note-gray)}.note.blue{background:var(--note-blue)}
.note.warn{background:var(--paper);border:2px dashed var(--danger-d);border-radius:12px}
.detail{width:1180px;position:relative;user-select:text;-webkit-user-select:text}
.meta{display:flex;flex-wrap:wrap;align-items:center;gap:8px 12px;margin-top:6px}
.sub{font-size:15.5px;color:var(--ink2)}
.needs{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin-top:10px;font-size:14px;color:var(--ink2)}
.needs button{border:1.5px solid var(--foundation-d);background:var(--foundation-c);border-radius:8px;padding:4px 11px;font-size:13.5px}
.io{display:grid;grid-template-columns:minmax(0,1fr) 56px minmax(0,1fr);gap:16px;align-items:center;margin:18px 0 20px;background:var(--paper);border:2px solid var(--hair);border-radius:12px;padding:12px 18px}
.io small{color:var(--ink2);font-size:12.5px;display:block}.io b{font-size:16px;display:block}.io span{color:var(--ink2);font-size:14px}
.under{display:grid;grid-template-columns:minmax(0,1.45fr) minmax(0,1fr);gap:20px;margin-top:20px;align-items:start}
.col{display:flex;flex-direction:column;gap:16px;min-width:0}
.card{background:var(--paper);border:2px solid var(--d);border-radius:14px;padding:16px 18px}
.card h3{margin:0 0 10px;font-size:16px}
.kv{width:100%;border-collapse:collapse;font-size:14.5px}
.kv td,.kv th{padding:8px 10px 8px 0;border-top:1px solid var(--hair);vertical-align:top;text-align:left}
.kv tr:first-child td{border-top:0}.kv td:first-child{width:34%;color:var(--ink2)}
.refs{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:8px}
.refs code{font-family:var(--mono);font-size:12.5px;color:var(--ink2);display:block}
.nav{display:flex;justify-content:space-between;gap:16px;margin-top:22px}
.nav button{border:2px solid var(--d);background:var(--c);border-radius:12px;padding:9px 16px;font-size:15px;font-weight:700;text-align:left}
.nav small{display:block;color:var(--ink2);font-size:12.5px;font-weight:400}
.stage{display:grid;grid-template-columns:minmax(0,1.2fr) minmax(0,1fr);background:var(--paper);border:2px solid var(--d);border-radius:14px;overflow:hidden;min-height:340px;margin-top:16px}
.fig{background:var(--s);display:flex;align-items:center;justify-content:center;padding:16px}.fig svg{width:100%;height:auto;max-height:340px}
.say{padding:20px 22px;display:flex;flex-direction:column;gap:12px;font-size:15px}.say h2{margin:0;font-size:21px}
.sl{display:grid;gap:4px;font-size:13.5px}.sl-h{display:flex;justify-content:space-between;gap:8px}.sl-h output{font-family:var(--mono);font-weight:700}
.sl input{width:100%;accent-color:var(--d)}
.res{background:var(--s);border:1px solid var(--hair);border-radius:10px;padding:11px 13px;font-size:14px}.res.bad{background:var(--danger-bg);border-color:var(--danger-d)}
.res b{display:block;font-size:16px;margin-bottom:3px}
.chips{display:flex;flex-wrap:wrap;gap:7px}.chips button{border:1.5px solid var(--line);background:var(--paper);border-radius:8px;padding:6px 12px;font-size:13.5px;text-align:left}
.chips button[aria-pressed=true]{background:var(--d);border-color:var(--d);color:var(--tab-fg);font-weight:700}
.code{list-style:none;margin:0;padding:8px 0;background:var(--note-gray);border-radius:9px;font-family:var(--mono);font-size:12.5px}
.code li{padding:3px 12px}.code li.on{background:var(--hl);font-weight:700}
`;

const STANDALONE_JS = `
(function(){
"use strict";
const DATA = JSON.parse(document.getElementById("fe-spec").textContent);
const SPEC = DATA.spec, LAYOUTS = DATA.layouts;
const ST = {reported:{l:"원문 확인",d:0},derived:{l:"원문 기반 유도",d:0},inferred:{l:"추론·예시",d:1},missing:{l:"원문 미기재",d:1}};
const $=s=>document.querySelector(s), view=$("#view"), world=$("#world");
const esc=s=>String(s??"").replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;").replace(/"/g,"&quot;");
const GO='<svg class="go" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3h5v5M17 3l-6 6M8 17H3v-5M3 17l6-6"/></svg>';
const PICS={
 path:'<circle cx="38" cy="30" r="10" fill="var(--paper)"/><circle cx="38" cy="88" r="10" fill="var(--paper)"/><circle cx="222" cy="30" r="10" fill="var(--paper)"/><circle cx="222" cy="88" r="10" fill="var(--paper)"/><path d="M52 30 Q130 6 206 30" stroke-dasharray="5 5" opacity=".55"/><path d="M52 88 Q130 112 206 88" stroke-dasharray="5 5" opacity=".55"/><path d="M52 30 L206 30 M198 24 L206 30 L198 36M52 88 L206 88 M198 82 L206 88 L198 94"/>',
 network:'<g fill="var(--paper)"><rect x="20" y="20" width="44" height="78" rx="8"/><rect x="82" y="32" width="40" height="54" rx="8"/><rect x="140" y="32" width="40" height="54" rx="8"/><rect x="198" y="20" width="44" height="78" rx="8"/><path d="M64 59 H82 M122 59 H140 M180 59 H198"/><path d="M42 20 V10 H220 V20" stroke-dasharray="5 4"/></g>',
 ode:'<path d="M22 92 H238" opacity=".35"/><path d="M28 84 L82 68 L136 52 L190 36 L232 24"/><circle cx="28" cy="84" r="6" fill="var(--paper)"/><circle cx="136" cy="52" r="5" fill="var(--paper)"/><circle cx="232" cy="24" r="7" fill="var(--d)"/>',
 metrics:'<g fill="var(--paper)"><path d="M26 96 H234"/><rect x="44" y="54" width="34" height="42" rx="6"/><rect x="108" y="36" width="34" height="60" rx="6"/><rect x="172" y="20" width="34" height="76" rx="6" fill="var(--c)"/></g>',
 generic:'<g fill="var(--paper)"><rect x="24" y="32" width="60" height="54" rx="10"/><rect x="102" y="32" width="60" height="54" rx="10"/><rect x="180" y="32" width="60" height="54" rx="10"/><path d="M84 59 H102 M162 59 H180"/></g>'
};
const still=matchMedia("(prefers-reduced-motion:reduce)");
let cur=SPEC.rootBoardId, hist=[], cam={x:32,y:74,k:.85}, W=1200, H=720, dots=!still.matches, tok=0;
const parentOf=id=>id===SPEC.rootBoardId?null:SPEC.boards[id]?SPEC.boards[id].parentId:SPEC.details[id]?SPEC.details[id].parentBoardId:null;
const titleOf=id=>SPEC.boards[id]?SPEC.boards[id].title.split(":")[0].trim():SPEC.details[id]?SPEC.details[id].title:esc(id);
const trailOf=id=>{const a=[];let c=id,g=0;while(c&&g<12){a.unshift(c);c=parentOf(c);g++}return a};
function apply(anim){
 world.classList.toggle("anim",!!anim&&!still.matches);
 world.style.transform="translate("+cam.x+"px,"+cam.y+"px) scale("+cam.k+")";
 let g=24*cam.k;while(g<14)g*=2;
 view.style.backgroundSize=g+"px "+g+"px";
 view.style.backgroundPosition=cam.x+"px "+cam.y+"px";
 $("#pct").textContent=Math.round(cam.k*100)+"%";
}
function clamp(){
 const m=120;
 cam.x=Math.min(innerWidth-m,Math.max(m-W*cam.k,cam.x));
 cam.y=Math.min(innerHeight-m,Math.max(m-H*cam.k,cam.y));
}
function fitCam(){
 const vw=innerWidth,vh=innerHeight,T=68,B=72,m=vw<760?16:36;
 const det=!!SPEC.details[cur],sx=(vw-2*m)/Math.max(1,W),sy=(vh-T-B)/Math.max(1,H);
 let k=det?Math.min(1,Math.max(.72,sx)):Math.min(1.05,sx,sy);
 if(!det&&k<.45)k=Math.min(sx,Math.max(.45,k));
 const x=W*k<=vw-2*m+1?(vw-W*k)/2:m, y=H*k<=vh-T-B?T+(vh-T-B-H*k)/2:T;
 return {x,y,k};
}
function zoom(f,cx=innerWidth/2,cy=innerHeight/2,an){
 const k=Math.max(.25,Math.min(2.5,cam.k*f)),r=k/cam.k;
 cam={k,x:cx-(cx-cam.x)*r,y:cy-(cy-cam.y)*r};clamp();apply(an);
}
function pt(b,s){return s==="r"?[b.x+b.w,b.y+b.h/2]:s==="l"?[b.x,b.y+b.h/2]:s==="t"?[b.x+b.w/2,b.y]:[b.x+b.w/2,b.y+b.h]}
function hz(s){return s==="l"||s==="r"}
function infer(a,b,fb){
 if(fb)return["b","b"];
 const dx=(b.x+b.w/2)-(a.x+a.w/2),dy=(b.y+b.h/2)-(a.y+a.h/2);
 if(Math.abs(dy)<Math.min(a.h,b.h)*.65)return dx>=0?["r","l"]:["l","r"];
 if(Math.abs(dx)<Math.max(a.w,b.w)*.75)return dy>=0?["b","t"]:["t","b"];
 return dy>0?["b","t"]:dx>=0?["r","l"]:["l","r"];
}
function drawWires(edges,conns){
 const boxes={};
 world.querySelectorAll("[data-n]").forEach(e=>{boxes[e.dataset.n]={x:e.offsetLeft,y:e.offsetTop,w:e.offsetWidth,h:e.offsetHeight}});
 let svg='<defs><marker id="ah" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse"><path d="M1 1 9 5 1 9" fill="none" stroke="context-stroke" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></marker></defs>',labs="";
 for(const c of conns||[]){
  svg+='<path d="M'+c.x1+','+c.y1+' L'+c.x2+','+c.y2+'" fill="none" stroke="var(--ink2)" stroke-width="2" stroke-dasharray="4 4" opacity=".55" marker-end="url(#ah)"/>';
 }
 for(const e of edges){
  const a=boxes[e.from],b=boxes[e.to];if(!a||!b)continue;
  const inf=infer(a,b,e.feedback),sa=e.fromSide||inf[0],sb=e.toSide||inf[1];
  const p=pt(a,sa),q=pt(b,sb);
  if(hz(sa)&&hz(sb)&&sa!==sb&&Math.abs(p[1]-q[1])<28){const y=(p[1]+q[1])/2;p[1]=q[1]=y}
  let P;
  if(e.detour!=null){const x=Math.max(...Object.values(boxes).map(v=>v.x+v.w))+28+18*e.detour,s=5*(e.detour%4),o=p[1]+13+s,k=q[1]-15-s;P=[p,[p[0],o],[x,o],[x,k],[q[0],k],q]}
  else if(sa===sb){const off=e.offset||(e.feedback?48:38);
   if(hz(sa)){const x=sa==="r"?Math.max(p[0],q[0])+off:Math.min(p[0],q[0])-off;P=[p,[x,p[1]],[x,q[1]],q]}
   else{const y=sa==="b"?Math.max(p[1],q[1])+off:Math.min(p[1],q[1])-off;P=[p,[p[0],y],[q[0],y],q]}}
  else if(hz(sa)&&hz(sb)){const x=(p[0]+q[0])/2;P=[p,[x,p[1]],[x,q[1]],q]}
  else if(!hz(sa)&&!hz(sb)){const y=(p[1]+q[1])/2+(e.lane||0);P=[p,[p[0],y],[q[0],y],q]}
  else P=[p,hz(sa)?[q[0],p[1]]:[p[0],q[1]],q];
  P=P.filter((v,i)=>!i||Math.hypot(v[0]-P[i-1][0],v[1]-P[i-1][1])>1);
  if(P.length<2)continue;
  let d="M"+P[0][0].toFixed(1)+","+P[0][1].toFixed(1);
  for(let i=1;i<P.length-1;i++){const A=P[i-1],B=P[i],C=P[i+1],l1=Math.hypot(B[0]-A[0],B[1]-A[1]),l2=Math.hypot(C[0]-B[0],C[1]-B[1]),r=Math.min(16,l1/2,l2/2);
   d+="L"+(B[0]+(A[0]-B[0])*r/l1).toFixed(1)+","+(B[1]+(A[1]-B[1])*r/l1).toFixed(1)+"Q"+B[0].toFixed(1)+","+B[1].toFixed(1)+" "+(B[0]+(C[0]-B[0])*r/l2).toFixed(1)+","+(B[1]+(C[1]-B[1])*r/l2).toFixed(1)}
  d+="L"+P[P.length-1][0].toFixed(1)+","+P[P.length-1][1].toFixed(1);
  const col=e.feedback?"var(--output-d)":"var(--line)";
  svg+='<path d="'+d+'" fill="none" stroke="'+col+'" stroke-width="2.8" '+(e.dashed?'stroke-dasharray="9 7"':'')+' '+(e.noArrow?'':'marker-end="url(#ah)"')+'/>';
  if(dots&&!e.noArrow)svg+='<circle r="5.2" fill="'+col+'"><animateMotion dur="'+(e.feedback||e.offset||e.detour!=null?4.4:2.6)+'s" repeatCount="indefinite" path="'+d+'"/></circle>';
  if(e.label){let best=-1,bi=1;for(let i=1;i<P.length;i++){const l=Math.hypot(P[i][0]-P[i-1][0],P[i][1]-P[i-1][1]);if(l>best){best=l;bi=i}}
   const vert=Math.abs(P[bi][0]-P[bi-1][0])<2&&P[bi][1]-P[bi-1][1]>70;
   const t=e.labelAt??(vert?.34:.5),A=P[bi-1],B=P[bi];labs+='<span class="lab" style="left:'+(A[0]+(B[0]-A[0])*t)+'px;top:'+(A[1]+(B[1]-A[1])*t)+'px">'+e.label+'</span>'}
 }
 world.querySelectorAll(".lab").forEach(e=>e.remove());
 const w=$("#wires");if(w){w.innerHTML=svg;w.insertAdjacentHTML("afterend",labs)}
}
function renderWidget(w,host){
 if(w.kind==="quiz"){
  let sel=null;
  const paint=()=>{
   const p=sel!==null?w.options[sel]:null;
   host.innerHTML='<div class="fig"><svg viewBox="0 0 460 280"><rect x="34" y="24" width="392" height="232" rx="14" fill="var(--paper)" stroke="var(--hair)"/><circle cx="230" cy="118" r="44" fill="'+(p===null?"var(--c)":p.correct?"var(--output-c)":"var(--danger-bg)")+'" stroke="'+(p===null?"var(--d)":p.correct?"var(--output-d)":"var(--danger-d)")+'" stroke-width="3"/><text x="230" y="130" text-anchor="middle" font-size="34" font-weight="700" fill="'+(p===null?"var(--d)":p.correct?"var(--output-d)":"var(--danger-d)")+'">'+(p===null?"?":p.correct?"✓":"✕")+'</text><text x="230" y="204" text-anchor="middle" font-size="14.5" fill="var(--ink)">'+(p===null?"오른쪽에서 답을 골라 보세요":p.correct?"정확해요!":"다른 보기를 눌러 비교해 보세요")+'</text></svg></div><div class="say"><h2>'+w.heading+'</h2><p>'+w.prompt+'</p><div class="chips">'+w.options.map((o,i)=>'<button type="button" data-q="'+i+'" aria-pressed="'+(sel===i)+'">'+o.label+'</button>').join("")+'</div><div class="res '+(p&&!p.correct?"bad":"")+'"><b>'+(p?(p.correct?"맞아요":"다시 생각해 보세요"):"답을 골라 보세요")+'</b>'+(p?p.explanation:"틀려도 이유를 알려 드려요.")+'</div></div>';
  };
  host.onclick=e=>{const b=e.target.closest("[data-q]");if(b){sel=+b.dataset.q;paint()}};
  paint();return;
 }
 if(w.kind==="stepper"){
  let idx=0;
  const paint=()=>{
   const st=w.steps[idx]||w.steps[0];
   host.innerHTML='<div class="fig"><svg viewBox="0 0 460 280"><rect x="20" y="20" width="420" height="240" rx="12" fill="var(--paper)" stroke="var(--hair)"/>'+w.steps.map((s,i)=>{const x=42+i*96,on=i===idx;return(i?'<line x1="'+(x-18)+'" y1="96" x2="'+x+'" y2="96" stroke="'+(i<=idx?"var(--d)":"var(--hair)")+'" stroke-width="3"/>':'')+'<rect x="'+x+'" y="66" width="78" height="60" rx="10" fill="'+(on?"var(--d)":i<idx?"var(--c)":"var(--s)")+'" stroke="var(--d)" stroke-width="2"/><text x="'+(x+39)+'" y="101" text-anchor="middle" font-size="12.5" font-weight="700" fill="'+(on?"var(--tab-fg)":"var(--ink)")+'">'+esc(s.label)+'</text>'}).join("")+'<rect x="42" y="152" width="376" height="84" rx="10" fill="var(--s)" stroke="var(--d)" stroke-width="1.5"/><text x="60" y="185" font-size="15" font-weight="700" fill="var(--ink)">'+esc(st.label)+'</text>'+(st.metrics||[]).map((m,i)=>'<text x="'+(60+i*170)+'" y="218" font-size="13.5" font-family="monospace" fill="var(--d)">'+esc(m.label+": "+m.value)+'</text>').join("")+'</svg></div><div class="say"><h2>'+w.heading+'</h2><p>'+w.lead+'</p><div class="chips">'+w.steps.map((s,i)=>'<button type="button" data-st="'+i+'" aria-pressed="'+(i===idx)+'">'+esc(s.label)+'</button>').join("")+'</div><div class="res"><b>'+st.title+'</b>'+st.description+'</div>'+(w.codeLines?'<ul class="code">'+w.codeLines.map((l,i)=>'<li class="'+((st.highlightLines||[]).includes(i)?"on":"")+'">'+esc(l)+'</li>').join("")+'</ul>':'')+'</div>';
  };
  host.onclick=e=>{const b=e.target.closest("[data-st]");if(b){idx=+b.dataset.st;paint()}};
  paint();return;
 }
 const vals={};for(const inp of w.inputs)vals[inp.id]=inp.defaultValue;
 const calc=()=>{
  if(w.preset==="ot_interpolation"){
   const t=vals.t??.5,x0=vals.x0??-.8,x1=vals.x1??.6,sm=vals.smin??.01,xt=(1-(1-sm)*t)*x0+t*x1,ut=x1-(1-sm)*x0;
   const X=u=>60+u*360,Y=v=>160-Math.max(-2.2,Math.min(2.2,v))*52;
   const cpts=[];for(let i=0;i<=20;i++){const u=i/20,yv=Math.sin(u*Math.PI/2)*x1+Math.cos(u*Math.PI/2)*x0;cpts.push(X(u).toFixed(1)+","+Y(yv).toFixed(1))}
   return{svg:'<svg viewBox="0 0 460 310"><rect x="40" y="28" width="396" height="244" rx="10" fill="var(--paper)" stroke="var(--hair)"/><line x1="60" y1="'+Y(0)+'" x2="420" y2="'+Y(0)+'" stroke="var(--hair)" stroke-dasharray="5 5"/><polyline points="'+cpts.join(" ")+'" fill="none" stroke="var(--ink2)" stroke-width="2" stroke-dasharray="6 5" opacity=".65"/><line x1="'+X(0)+'" y1="'+Y(x0)+'" x2="'+X(1)+'" y2="'+Y(x1+sm*x0)+'" stroke="var(--d)" stroke-width="4" stroke-linecap="round"/><line x1="'+X(t)+'" y1="66" x2="'+X(t)+'" y2="232" stroke="var(--ink2)" stroke-width="1.5" stroke-dasharray="4 4"/><circle cx="'+X(0)+'" cy="'+Y(x0)+'" r="7" fill="var(--paper)" stroke="var(--d)" stroke-width="2.5"/><circle cx="'+X(1)+'" cy="'+Y(x1+sm*x0)+'" r="7" fill="var(--paper)" stroke="var(--output-d)" stroke-width="2.5"/><circle cx="'+X(t)+'" cy="'+Y(xt)+'" r="9" fill="var(--d)"/><text x="60" y="294" font-size="13" fill="var(--ink2)">t = 0 (x₀)</text><text x="366" y="294" font-size="13" fill="var(--ink2)">t = 1 (x₁)</text><text x="64" y="52" font-size="12.5" fill="var(--d)" font-weight="700">실선: OT 직선 경로</text><text x="215" y="52" font-size="12.5" fill="var(--ink2)">점선: 곡선 확산 경로 비교</text><text x="64" y="254" font-size="13.5" font-family="monospace" fill="var(--ink)">x_t = '+xt.toFixed(3)+' · u_t = '+(ut>=0?"+":"")+ut.toFixed(3)+'</text></svg>',
    t:"t = "+t.toFixed(2)+"에서 위치 x_t = "+xt.toFixed(3),b:"목표 속도 u_t = "+ut.toFixed(3)+"로 t가 바뀌어도 속도가 일정해요.",bad:false};
  }
  if(w.preset==="pixel_bpd_shift"){
   const raw=vals.raw_bpd??-4,R=Math.max(.5,vals.half_range??1),sh=Math.log2(256/(2*R)),tot=raw+sh;
   return{svg:'<svg viewBox="0 0 460 280"><rect x="40" y="20" width="396" height="226" rx="10" fill="var(--paper)" stroke="var(--hair)"/><text x="238" y="130" text-anchor="middle" font-size="28" font-family="monospace" font-weight="700" fill="'+(tot<=0?"var(--danger-d)":"var(--output-d)")+'">'+raw.toFixed(2)+' + '+sh.toFixed(2)+' = '+tot.toFixed(2)+' BPD</text></svg>',
    t:"보정 후 최종 BPD = "+tot.toFixed(2)+" bits/dim",b:"축소 배율 "+Math.round(256/(2*R))+"배의 야코비안 보정 +"+sh.toFixed(2)+"가 붙어요.",bad:tot<=0};
  }
  const nfe=Math.max(4,vals.nfe??20),curv=vals.curv??.2,err=(curv*1.8)/Math.pow(nfe/4,1.15),bad=err>.22;
  const pts=[];for(let i=0;i<=30;i++){const u=i/30;pts.push((60+u*350).toFixed(1)+","+(225-(u+curv*.45*Math.sin(Math.PI*u))*135).toFixed(1))}
  return{svg:'<svg viewBox="0 0 460 280"><rect x="40" y="20" width="396" height="226" rx="10" fill="var(--paper)" stroke="var(--hair)"/><polyline points="'+pts.join(" ")+'" fill="none" stroke="'+(bad?"var(--danger-d)":"var(--d)")+'" stroke-width="3.5"/><text x="64" y="232" font-size="13.5" font-family="monospace" fill="var(--ink)">NFE = '+nfe+' · 상대 오차 지수 ≈ '+err.toFixed(3)+'</text></svg>',
   t:bad?"스텝이 부족해 궤적이 어긋나요":"직선에 가까워 적은 NFE로 안정적이에요",b:"곡률 "+curv.toFixed(1)+", NFE "+nfe+"회 기준 직관 비교입니다.",bad};
 };
 host.innerHTML='<div class="fig"></div><div class="say"><h2>'+w.heading+'</h2><p>'+w.lead+'</p>'+w.inputs.map(i=>'<label class="sl"><span class="sl-h"><span>'+esc(i.label)+'</span><output data-o="'+esc(i.id)+'"></output></span><input type="range" data-i="'+esc(i.id)+'" min="'+i.min+'" max="'+i.max+'" step="'+i.step+'" value="'+i.defaultValue+'"></label>').join("")+'<div class="res"></div>'+(w.footnote?'<p style="font-size:12.5px;color:var(--ink2);margin:0">'+w.footnote+'</p>':'')+'</div>';
 const sync=()=>{
  const c=calc();host.querySelector(".fig").innerHTML=c.svg;
  const r=host.querySelector(".res");r.className="res"+(c.bad?" bad":"");r.innerHTML="<b>"+esc(c.t)+"</b>"+esc(c.b);
  for(const i of w.inputs){const o=host.querySelector('[data-o="'+i.id+'"]');if(o)o.textContent=vals[i.id]+(i.unit?" "+i.unit:"")}
 };
 host.oninput=e=>{const id=e.target.dataset.i;if(id){vals[id]=Number(e.target.value);sync()}};
 sync();
}
function drawBoard(id){
 const b=SPEC.boards[id],L=LAYOUTS[id],isRoot=b.kind==="root";
 let h='<div class="ttl abs" style="left:0;top:0;width:'+L.headerRect.w+'px"><h1>'+b.title+'</h1><p>'+b.subtitle+'</p></div>';
 if(b.startCard&&L.startCardRect){const r=L.startCardRect;h+='<button class="node r-foundation" data-go="'+esc(b.startCard.targetId)+'" style="left:'+r.x+'px;top:'+r.y+'px;width:'+r.w+'px">'+GO+'<span class="t">'+b.startCard.title+'</span><span class="x">'+b.startCard.summary+'</span></button>'}
 for(const s of L.sections)h+='<div class="sec r-'+s.region+' '+(s.dashed?"dashed":"")+'" style="left:'+s.rect.x+'px;top:'+s.rect.y+'px;width:'+s.rect.w+'px;height:'+s.rect.h+'px"><b>'+s.title+'</b></div>';
 if(L.traceSectionRect&&b.traceTitle){const r=L.traceSectionRect;h+='<div class="tband" style="left:'+r.x+'px;top:'+r.y+'px;width:'+r.w+'px;height:'+r.h+'px"><div class="thead"><span>'+b.traceTitle+'</span>'+(b.traceBadge?'<span class="tpill">'+b.traceBadge+'</span>':'')+'</div></div>'}
 h+='<svg id="wires" aria-hidden="true"></svg>';
 for(const pn of L.nodes){
  const n=pn.node,r=pn.rect,st=ST[n.status]||ST.reported,go=n.targetBoardId||n.id,pre=b.kind==="foundations"?(pn.index+1)+". ":"";
  h+='<button class="node r-'+n.region+' '+(isRoot?"big":"")+' '+(st.d?"dashed":"")+'" data-n="'+esc(n.id)+'" data-go="'+esc(go)+'" style="left:'+r.x+'px;top:'+r.y+'px;width:'+r.w+'px;min-height:'+r.h+'px">'+GO+'<span class="t">'+pre+n.title+'</span>'+(isRoot&&n.schematic?'<svg class="pic" viewBox="0 0 260 118" fill="none" stroke="var(--d)" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round">'+(PICS[n.schematic]||PICS.generic)+'</svg>':n.subtitle?'<span class="m">'+n.subtitle+'</span>':'')+'<span class="x">'+n.summary+'</span>'+((n.badge||n.status!=="reported"||n.statusLabel)?'<span class="foot">'+(n.badge?'<span class="bg r-'+n.badge.tone+'">'+n.badge.label+'</span>':'')+((n.status!=="reported"||n.statusLabel)?'<span class="st '+n.status+'">'+(n.statusLabel||st.l)+'</span>':'')+'</span>':'')+'</button>';
 }
 for(const pn of L.traceNotes){
  const n=pn.note,r=pn.rect;
  h+='<div class="tcard r-'+(n.region||"neutral")+' '+(n.dashed?"dashed":"")+'" style="left:'+r.x+'px;top:'+r.y+'px;width:'+r.w+'px;min-height:'+r.h+'px"><div class="tcard-h">'+(n.stepLabel?'<span class="tstep">'+esc(n.stepLabel)+'</span>':'')+'<h3>'+n.title+'</h3></div>'+(n.highlight?'<div class="thl">'+n.highlight+'</div>':'')+'<p>'+n.body+'</p></div>';
 }
 for(const pn of L.notes){
  const n=pn.note,r=pn.rect;
  if(isRoot)h+='<div class="lcard" style="left:'+r.x+'px;top:'+r.y+'px;width:'+r.w+'px;min-height:'+r.h+'px"><h3>'+n.title+'</h3><p>'+n.body+'</p></div>';
  else h+='<div class="note abs '+(n.tone||"")+'" style="left:'+r.x+'px;top:'+r.y+'px;width:'+r.w+'px;min-height:'+r.h+'px"><h3>'+n.title+'</h3><p>'+n.body+'</p></div>';
 }
 world.innerHTML=h;W=L.width;H=L.height;drawWires(b.edges,L.traceConnectors);
}
function drawDetail(id){
 const d=SPEC.details[id],st=ST[d.status]||ST.reported,pb=SPEC.boards[d.parentBoardId];
 const sibs=pb?pb.nodes.filter(n=>!n.targetBoardId&&SPEC.details[n.id]).map(n=>n.id):[],si=sibs.indexOf(id);
 let h='<article class="detail r-'+d.region+'"><div class="ttl"><h1>'+d.title+'</h1><div class="meta"><span class="st '+d.status+'">'+(d.statusLabel||st.l)+'</span>'+(d.subtitle?'<span class="sub">'+d.subtitle+'</span>':'')+'</div><p style="margin-top:8px">'+d.oneLiner+'</p>'+(d.prerequisites&&d.prerequisites.length?'<div class="needs"><span>먼저 알면 쉬운 원리</span>'+d.prerequisites.map(p=>'<button data-go="'+esc(p)+'">'+titleOf(p)+'</button>').join("")+'</div>':'')+'</div>';
 if(d.io)h+='<div class="io"><div><small>들어오는 것</small><b>'+d.io.inputTitle+'</b><span>'+d.io.inputSub+'</span></div><svg viewBox="0 0 56 24" fill="none" stroke="var(--line)" stroke-width="2.8"><path d="M4 12h44m-9-8 9 8-9 8"/></svg><div><small>나가는 것</small><b>'+d.io.outputTitle+'</b><span>'+d.io.outputSub+'</span></div></div>';
 if(d.widgets&&d.widgets.length)h+='<section class="stage" id="fe-stage"></section>';
 h+='<div class="under"><div class="col">'+(d.rows.length?'<section class="card"><h3>값과 규칙</h3><table class="kv"><tbody>'+d.rows.map(r=>'<tr><td>'+r.label+'</td><td>'+r.value+'</td></tr>').join("")+'</tbody></table></section>':'')+(d.compareTable?'<section class="card"><h3>'+d.compareTable.title+'</h3><table class="kv"><thead><tr>'+d.compareTable.headers.map(x=>'<th>'+x+'</th>').join("")+'</tr></thead><tbody>'+d.compareTable.rows.map(r=>'<tr>'+r.map(x=>'<td>'+x+'</td>').join("")+'</tr>').join("")+'</tbody></table></section>':'')+(d.deeper&&d.deeper.length?'<section class="card"><h3>더 깊이 보기</h3>'+d.deeper.map(p=>'<p>'+p+'</p>').join("")+'</section>':'')+'</div><div class="col">'+(d.analogy?'<div class="note pink"><h3>비유하면</h3><p>'+d.analogy+'</p></div>':'')+(d.numericExample?'<div class="note blue"><h3>'+(d.numericExample.title||"숫자로 보면")+'</h3><p>'+d.numericExample.body+'</p></div>':'')+(d.warnings&&d.warnings.length?'<div class="note warn"><h3>조심할 점</h3>'+d.warnings.map(w=>'<p>'+w+'</p>').join("")+'</div>':'')+(d.usedIn&&d.usedIn.length?'<div class="note blue"><h3>이 원리를 쓰는 곳</h3><div class="needs">'+d.usedIn.map(u=>'<button data-go="'+esc(u)+'">'+titleOf(u)+'</button>').join("")+'</div></div>':'')+(d.refs.length?'<div class="note gray"><h3>논문 근거 위치</h3><ul class="refs">'+d.refs.map(r=>'<li><span>'+r.note+'</span><code>'+r.location+(r.page?' (p.'+r.page+')':'')+'</code></li>').join("")+'</ul></div>':'')+'</div></div>';
 if(si>0||si>=0&&si<sibs.length-1)h+='<div class="nav">'+(si>0?'<button data-go="'+esc(sibs[si-1])+'"><small>이전 블록</small>'+titleOf(sibs[si-1])+'</button>':'<span></span>')+(si>=0&&si<sibs.length-1?'<button data-go="'+esc(sibs[si+1])+'"><small>다음 블록</small>'+titleOf(sibs[si+1])+'</button>':'<span></span>')+'</div>';
 h+='</article>';world.innerHTML=h;
 if(d.widgets&&d.widgets.length)renderWidget(d.widgets[0],$("#fe-stage"));
 const el=world.querySelector(".detail");W=el?el.offsetWidth:1180;H=el?Math.max(540,el.offsetHeight):720;
}
function chrome(){
 $("#back").disabled=!hist.length&&!parentOf(cur);
 const tr=trailOf(cur);
 $("#crumb").innerHTML=tr.map((id,i)=>(i?"<span>/</span>":"")+'<button data-go="'+esc(id)+'" '+(i===tr.length-1?'aria-current="page"':'')+'>'+(i?titleOf(id):"전체 지도")+'</button>').join("");
 const rb=SPEC.boards[SPEC.rootBoardId],groups=[];
 if(SPEC.foundationsBoardId&&SPEC.boards[SPEC.foundationsBoardId])groups.push(SPEC.boards[SPEC.foundationsBoardId]);
 for(const n of rb.nodes)groups.push(SPEC.boards[n.targetBoardId]||{id:n.id,region:n.region,nodes:[]});
 $("#toc").innerHTML='<header><span>탐색 목차</span><button id="tocx">닫기</button></header><button data-go="'+esc(SPEC.rootBoardId)+'" class="'+(cur===SPEC.rootBoardId?"on":"")+'">전체 지도</button>'+groups.map(g=>'<button data-go="'+esc(g.id)+'" class="l1 r-'+g.region+' '+(cur===g.id?"on":"")+'">'+titleOf(g.id)+'</button>'+g.nodes.map(n=>{const id=n.targetBoardId||n.id;return'<button data-go="'+esc(id)+'" class="l2 '+(cur===id?"on":"")+'">'+n.title+'</button>'}).join("")).join("");
}
async function show(id,anim){
 const my=++tok;
 if(anim&&!still.matches){world.style.opacity=0;await new Promise(r=>setTimeout(r,150));if(my!==tok)return}
 cur=id;SPEC.boards[id]?drawBoard(id):drawDetail(id);chrome();
 cam=fitCam();apply(false);world.style.opacity=1;
}
function go(id,push=true){if(!id||id===cur||(!SPEC.boards[id]&&!SPEC.details[id]))return;if(push)hist.push(cur);show(id,true)}
$("#back").onclick=()=>{if(hist.length)go(hist.pop(),false);else{const p=parentOf(cur);if(p)go(p,false)}};
$("#zi").onclick=()=>zoom(1.25,undefined,undefined,true);
$("#zo").onclick=()=>zoom(.8,undefined,undefined,true);
$("#pct").onclick=()=>zoom(1/cam.k,undefined,undefined,true);
$("#fit").onclick=()=>{cam=fitCam();apply(true)};
$("#dots").onclick=()=>{dots=!dots;$("#dots").textContent=dots?"흐름 멈추기":"흐름 보기";if(SPEC.boards[cur])drawWires(SPEC.boards[cur].edges,LAYOUTS[cur].traceConnectors)};
$("#theme").onclick=()=>{document.documentElement.classList.toggle("dark")};
const setToc=v=>{$("#toc").hidden=!v;$("#tocb").setAttribute("aria-expanded",String(v))};
$("#tocb").onclick=()=>setToc($("#toc").hidden);
const ptr=new Map();let moved=false,start=null;
document.addEventListener("click",e=>{if(e.target.id==="tocx"){setToc(false);return}const b=e.target.closest("[data-go]");if(b&&!moved){setToc(false);go(b.dataset.go)}});
view.addEventListener("pointerdown",e=>{moved=false;if(e.button||e.target.closest("input,select,.stage,.refs,.kv"))return;ptr.set(e.pointerId,[e.clientX,e.clientY]);start=[e.clientX,e.clientY]});
addEventListener("pointermove",e=>{const p=ptr.get(e.pointerId);if(!p)return;const n=[e.clientX,e.clientY];if(!moved&&Math.hypot(n[0]-start[0],n[1]-start[1])<5)return;moved=true;view.classList.add("drag");cam.x+=n[0]-p[0];cam.y+=n[1]-p[1];ptr.set(e.pointerId,n);clamp();apply(false)});
for(const t of["pointerup","pointercancel"])addEventListener(t,e=>{ptr.delete(e.pointerId);view.classList.remove("drag")});
view.addEventListener("wheel",e=>{e.preventDefault();const u=e.deltaMode?18:1;if(e.ctrlKey||e.metaKey)zoom(Math.exp(-Math.max(-60,Math.min(60,e.deltaY*u))*.008),e.clientX,e.clientY);else{cam.x-=(e.shiftKey&&!e.deltaX?e.deltaY:e.deltaX)*u;cam.y-=(e.shiftKey&&!e.deltaX?0:e.deltaY)*u;clamp();apply(false)}},{passive:false});
addEventListener("keydown",e=>{if(e.target.matches("input,select,textarea"))return;if(e.key==="Escape"){if(!$("#toc").hidden)setToc(false);else{const p=parentOf(cur);if(p)go(p)}}else if(e.key==="+"||e.key==="=")zoom(1.25,undefined,undefined,true);else if(e.key==="-")zoom(.8,undefined,undefined,true);else if(e.key==="0")$("#fit").click()});
addEventListener("resize",()=>{cam=fitCam();apply(false)});
$("#dots").textContent=dots?"흐름 멈추기":"흐름 보기";
show(cur,false);
})();
`;

/**
 * Build a 100% self-contained single-file offline HTML explorer from any FlowExplorerSpec.
 * All `$...$` LaTeX is pre-rendered into native `<math>` MathML at export time so it works
 * completely offline from `file://` with zero external URLs or font CDNs.
 */
export function exportFlowExplorerHtml(spec: FlowExplorerSpec): string {
  const layouts: Record<string, BoardLayout> = {};
  for (const [id, board] of Object.entries(spec.boards)) {
    layouts[id] = computeBoardLayout(board);
  }
  const renderedSpec = preRenderSpecForOfflineHtml(spec);
  // Also pre-render board node/note texts mirrored inside layouts
  for (const layout of Object.values(layouts)) {
    layout.nodes = layout.nodes.map((pn) => ({
      ...pn,
      node:
        renderedSpec.boards[
          Object.keys(renderedSpec.boards).find((bid) =>
            renderedSpec.boards[bid].nodes.some((rn) => rn.id === pn.node.id),
          ) ?? ''
        ]?.nodes.find((rn) => rn.id === pn.node.id) ?? pn.node,
    }));
    layout.sections = layout.sections.map((s) => ({ ...s, title: m(s.title) }));
    layout.traceNotes = layout.traceNotes.map((pn) => ({
      ...pn,
      note: renderNoteMath(pn.note),
    }));
    layout.notes = layout.notes.map((pn) => ({
      ...pn,
      note: renderNoteMath(pn.note),
    }));
  }

  const payload = safeInlineJson({ spec: renderedSpec, layouts });
  const title = escapeHtmlAttr(spec.paperTitle || 'Sasoo Flow Explorer');

  return `<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; frame-src 'none'; base-uri 'none'">
<title>${title} — Sasoo Flow Explorer</title>
<style>${STANDALONE_CSS}</style>
</head>
<body>
<div id="view"><div id="world"></div></div>
<nav class="bar" id="top" aria-label="현재 위치"><button id="back">← 뒤로</button><i class="sep"></i><div id="crumb"></div></nav>
<div class="bar" id="tools" role="toolbar" aria-label="화면 도구">
  <button id="zo" aria-label="축소">−</button><button id="pct" title="100%로 보기">100%</button><button id="zi" aria-label="확대">+</button>
  <i class="sep"></i><button id="fit">화면 맞춤</button><button id="dots">흐름 멈추기</button><button id="theme">테마 전환</button><button id="tocb" aria-expanded="false">목차</button>
</div>
<aside id="toc" hidden aria-label="목차"></aside>
<noscript>이 지도는 JavaScript가 필요합니다. 브라우저에서 JavaScript를 켜 주세요.</noscript>
<script type="application/json" id="fe-spec">${payload}</script>
<script>${STANDALONE_JS}</script>
</body>
</html>`;
}
