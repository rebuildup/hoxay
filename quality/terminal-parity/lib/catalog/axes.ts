/**
 * The five evaluation axes of the herdr TUI ⇄ hoxay comparison
 * (issue #640).
 *
 * The comparison used to be one flat list of scenarios, which made three
 * different mistakes easy:
 *
 *   1. "every herdr RPC method is classified" was read as "hoxay is
 *      functionally compatible" — classification says nothing about
 *      whether the function *works*;
 *   2. "hoxay needs fewer clicks" was read as "hoxay is easier to use" —
 *      a count says nothing about discoverability, feedback or how the
 *      work feels;
 *   3. "hoxay met the response budget" was read as "hoxay is at least as
 *      fast" — a budget is a floor, not a comparison.
 *
 * Each axis therefore states what evidence *admits* it, what does NOT
 * prove it, and how it is closed. An axis is only closed by its own
 * evidence; nothing else can close it.
 */
import { CATALOG, type Axis, type Scenario } from "../../catalog.ts";

export type EvidenceKind = Scenario["evidence"];

export interface AxisDefinition {
  axis: Axis;
  title: string;
  /** the question this axis answers */
  question: string;
  /** the evidence kinds this axis admits */
  admitted: EvidenceKind[];
  /** the inference this axis must NOT be used for */
  notProof: string;
  /** how the axis is closed */
  closeRule: string;
}

export const AXES: AxisDefinition[] = [
  {
    axis: "coverage",
    title: "機能網羅性",
    question: "hoxay は TUI が持つ機能を、同じ用途で提供しているか (抜けている機能はないか)",
    admitted: ["measured", "contract"],
    notProof:
      "RPC method の分類完了は「その口子calling出す形が存在する」ことしか示さない。分類は機能互換性の証明ではない — 実call が実際に成立することは effectiveness 軸で別途確かめる",
    closeRule:
      "TUI 側の全可視機能が「hoxay に実装済み」または「意図的な保留/対象外として分類済み」で、保留の理由が書かれている",
  },
  {
    axis: "effectiveness",
    title: "機能成立性",
    question: "提供すると宣言した機能は、実際の作業の中で本当に成立するか",
    admitted: ["measured", "contract"],
    notProof:
      "UI にボタンが存在すること、RPC が whitelist にあることは成立の証明ではない。実物体 (pane が受け取ったバイト、選択できた範囲、できたレイアウト) で確かめるまで「成立していない」",
    closeRule:
      "各機能が「実物体への到達」で確認されている。UI 上の存在や分類は根拠にならない",
  },
  {
    axis: "experience",
    title: "操作体験",
    question: "ユーザーはその操作を自然に行え、結果を理解できるか (手数・発見しやすさ・情報提示・フィードバック)",
    admitted: ["measured", "contract"],
    notProof:
      "操作回数の比較は操作体験の証明ではない。回数が少ないことは「到達前的の案内が無い・迷わせる・フィードバックが無い」ことを隠す。同じ手数でも、目的地が見つかるか・結果が分かるかで評価は変わる",
    closeRule:
      "到達手数に加え、発見のしやすさ・状態の提示・失敗時の反馈まで確認している",
  },
  {
    axis: "workflow",
    title: "ワークフロー成立性",
    question: "連続した開発作業を、中断や TUI への退避なしに完遂できるか",
    admitted: ["measured", "contract"],
    notProof:
      "個別操作の成功は連続作業の成立を証明しない。作業の途中で戻れるか・追えるか・中断されないかが問われる",
    closeRule:
      "実ツール (編集・agent・スクロール・切替・再接続) を使う一連の作業が、両クライアントで同じ観測可能な結果に到達している",
  },
  {
    axis: "performance",
    title: "性能・信頼性",
    question: "応答・起動・安定性・復旧は、日常使用に耐えるか",
    admitted: ["measured"],
    notProof:
      "許容性能契約 (response budget) の通過は「同等以上」ではない。contract は下限であり、同一ホスト・同一負荷で相手クライアントとの差が別途必要。_AXIS の判定は「基準内/基準外」であり「対等」は含意しない",
    closeRule:
      "同一条件の対比値と、contract 違反の有無の両方を示す。片方だけの記載は不可",
  },
];

export function axisDefinition(axis: Axis): AxisDefinition {
  const found = AXES.find((a) => a.axis === axis);
  if (!found) throw new Error(`unknown axis: ${axis}`);
  return found;
}

export type AxisStatus = "closed" | "open" | "not-started";

export interface AxisVerdict {
  axis: Axis;
  title: string;
  status: AxisStatus;
  /** scenario ids that are still open in this axis */
  openScenarios: { id: string; dimension: string; evidence: EvidenceKind }[];
  /** scenarios that count as evidence for this axis */
  closedScenarios: string[];
  /** the proxy warning that applies to this axis */
  notProof: string;
}

/**
 * Compute the per-axis verdict from the catalog and the phases that
 * have run. A scenario counts as closed when
 *
 *   - its evidence kind is `contract` (an already-passed, named
 *     contract covers it) or `manual` **and** the manual leg reported a
 *     result, or
 *   - its evidence kind is `measured` and every phase it lists has run
 *     and passed.
 *
 * A phase that never ran is never a pass.
 */
export function computeAxisVerdicts(
  phasePass: Map<string, boolean>,
  manualDone: Set<string> = new Set(),
): AxisVerdict[] {
  return AXES.map((def) => {
    const rows = CATALOG.filter((s) => s.axis === def.axis);
    const openScenarios: AxisVerdict["openScenarios"] = [];
    const closedScenarios: string[] = [];
    for (const row of rows) {
      const required = row.phases ?? [row.id.split(".")[0] ?? row.id];
      const measuredOk =
        row.evidence === "measured" &&
        required.every((phase) => phasePass.get(phase) === true);
      const contractOk = row.evidence === "contract";
      const manualOk = row.evidence === "manual" && manualDone.has(row.id);
      if (measuredOk || contractOk || manualOk) closedScenarios.push(row.id);
      else openScenarios.push({ id: row.id, dimension: row.dimension, evidence: row.evidence });
    }
    const status: AxisStatus =
      closedScenarios.length === 0
        ? "not-started"
        : openScenarios.length === 0
          ? "closed"
          : "open";
    return {
      axis: def.axis,
      title: def.title,
      status,
      openScenarios,
      closedScenarios,
      notProof: def.notProof,
    };
  });
}
