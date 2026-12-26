export interface SystemInfo {
  hostname: string
  os: string
  distribution: string | null
  kernel: string
  arch: string
  uptime_seconds: number
  cpu_model: string | null
  cpu_cores: number
  is_arm: boolean
  arm_board_model?: string | null
  panel_version: string
  build_commit?: string
  memory_total_bytes: number | null
  disk_total_bytes: number | null
}

export interface CpuFreqPolicy {
  id: string
  cpus: number[]
  cur_mhz: number | null
  min_mhz: number | null
  max_mhz: number | null
  hw_max_mhz: number | null
  governor: string | null
}

export interface MonitorPolicy {
  eco_mode_enabled: boolean
  eco_mode_active: boolean
  eco_mode_threshold_mb: number
  eco_reason: string
  interval_ms: number
  host_cores: number
  host_memory_mb: number
}

export interface RealtimeMonitorData {
  timestamp: number | null
  cpu: {
    percent: number | null
    cores_percent: (number | null)[]
    frequency_mhz: number | null
    max_frequency_mhz?: number | null
    governor?: string | null
    policies?: CpuFreqPolicy[]
  }
  memory: {
    total: number | null
    used: number | null
    free: number | null
    percent: number | null
    swap_total: number | null
    swap_used: number | null
    swap_percent: number | null
  }
  disk: {
    total: number | null
    used: number | null
    free: number | null
    percent: number | null
    status?: string
    updated_at?: number | null
    read_bytes_sec: number | null
    write_bytes_sec: number | null
  }
  network: {
    rx_bytes_sec: number | null
    tx_bytes_sec: number | null
    total_rx_bytes: number | null
    total_tx_bytes: number | null
  }
  load_avg: [number | null, number | null, number | null]
  monitor?: MonitorPolicy
}
