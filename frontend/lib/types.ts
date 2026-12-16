// Shapes mirror the Rust API (backend/src/*). Money is always a decimal STRING, never a float.
export type Env = "TESTNET" | "LIVE MAINNET";

export interface Network {
  chain_id: number; key: string; name: string; kind: "mainnet" | "testnet"; native_symbol: string;
  explorer_url: string; confirmations: number; enabled: boolean; environment_label: Env;
}
export interface Me { user_id: string; address: string; session_expires_at: string }
export interface Holding {
  symbol: string; token_address: string | null; decimals: number; raw_balance: string;
  balance: string | null; price_usd: string | null; value_usd: string | null;
}
export interface Portfolio {
  explanation:{valuation:string[];limitations:string[]};
  chain_id: number; network: string; environment: "mainnet" | "testnet"; address: string; holdings: Holding[];
  total_usd: string | null; unpriced_assets: string[]; oldest_price_age_secs: number | null; as_of: string;
}
export interface SnapshotPoint { taken_at: string; total_usd: string | null }
export type RiskLevel = "low" | "medium" | "high" | "critical";
export interface RiskMetric { name: string; value: string; limit: string | null }
export interface RiskAssessment {
  level: RiskLevel; score: number; warnings: string[]; blocking: string[]; recommendations: string[]; metrics: RiskMetric[];
}
export interface Opportunity {
  pool_id: string; chain_id: number; chain: string; protocol: string; symbol: string; pool_meta: string | null;
  tvl_usd: string; apy_total: string; apy_base: string | null; apy_reward: string | null; stablecoin: boolean;
  il_risk: boolean; multi_asset_exposure: boolean; outlier: boolean;
}
export interface ScoreComponent { name: string; points: string; max_points: number; explanation: string }
export interface Recommendation {
  explanation:{reasons:string[];risks:string[];costs:string[]};
  opportunity: Opportunity; score: { total: string; components: ScoreComponent[] }; risk: RiskAssessment;
  why_this: string[]; why_not_others: string[]; risks: string[]; fees: string[]; loss_scenarios: string[];
  projected_yearly_yield_usd: string; projection_note: string;
}
export interface Analysis {
  recommendations: Recommendation[]; excluded_examples: { pool_id: string; protocol: string; symbol: string; chain: string; apy_total: string; reasons: string[] }[];
  pools_considered: number; pools_blocked: number; generated_at: string; data_source: string;
}
export interface Strategy {
  risk_tolerance: "conservative" | "balanced" | "aggressive"; max_tx_value_usd: string; max_position_usd: string;
  max_protocol_exposure_pct: string; max_chain_exposure_pct: string; max_slippage_bps: number; max_gas_usd: string;
  min_tvl_usd: string; allowed_chains: number[]; allowed_protocols: string[]; automation_enabled: boolean; emergency_paused: boolean;
}
export interface Simulation { success: boolean; gas_limit: number | null; revert_reason: string | null; max_fee_per_gas_wei: string | null; max_priority_fee_per_gas_wei?: string | null; max_gas_cost_wei: string | null; block_number: number }
export interface UnsignedRequest {
  chain_id: number; from: string; to: string; value_wei: string; data: string; gas_limit: number;
  nonce: number; max_fee_per_gas: string | null; max_priority_fee_per_gas: string | null; tx_type: number;
}
export interface PrepareResponse {
  id: string | null; intent_hash: string | null; environment: Env; network: string; blocked: boolean; request: UnsignedRequest;
  simulation: Simulation; risk: RiskAssessment; expires_at: string;
}
export type TxStatus = "prepared" | "submitted" | "confirmed" | "reverted" | "expired" | "dropped";
export interface Tx {
  id: string; chain_id: number; from_address: string; to_address: string; value_wei: string; label: string; status: TxStatus;
  tx_hash: string | null; gas_used: number | null; effective_gas_price: string | null; block_number: number | null;
  created_at: string; submitted_at: string | null; confirmed_at: string | null; expires_at: string;
  environment: Env | null; explorer_url: string | null; risk: RiskAssessment; simulation: Simulation;
}
export interface AgentStatus { name: string; description: string; permissions: string[]; last_status: string | null; last_run_at: string | null; last_summary: string | null }
export interface AgentOutput {
  summary: string; confidence: number; risk_level: RiskLevel; tools_used: string[];
  actions: { kind: string; description: string; requires_user_approval: boolean; payload: unknown }[]; data: unknown;
}
export interface Activity { id: number; event_type: string; details: Record<string, unknown>; created_at: string }
export interface Route {
  slippage_bps:number;
  provider: string; route: string; source_chain: number; destination_chain: number; input_token: string; output_token: string;
  amount: string; expected_output: string; minimum_output: string; fees: { name: string; amount_usd: string | null; token_symbol: string | null }[];
  estimated_gas_usd: string | null; estimated_duration_secs: number | null;
  transaction: { chain_id: number; to: string; data: string; value_wei: string; gas_limit: string | null };
  approval: { token: string; spender: string; amount: string; approve_calldata: string } | null;
  risk_warnings: string[]; expires_at: string; status: "quoted";
}
export interface BridgeStatus { status: "pending" | "done" | "failed" | "not_found"; substatus: string | null; receiving_tx_hash: string | null }
