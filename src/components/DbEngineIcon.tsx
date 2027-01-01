import type { DbType } from "@/lib/ipc";

export interface EngineMeta {
  id: DbType;
  label: string;
  shortLabel: string;
  color: string;
  softBg: string;
}

export const DB_ENGINE_META: Record<DbType, EngineMeta> = {
  mysql: {
    id: "mysql",
    label: "MySQL",
    shortLabel: "MySQL",
    color: "#00758f",
    softBg: "rgba(0, 117, 143, 0.16)",
  },
  mariadb: {
    id: "mariadb",
    label: "MariaDB",
    shortLabel: "Maria",
    color: "#c97b63",
    softBg: "rgba(201, 123, 99, 0.16)",
  },
  postgres: {
    id: "postgres",
    label: "PostgreSQL",
    shortLabel: "PG",
    color: "#4f86f7",
    softBg: "rgba(79, 134, 247, 0.16)",
  },
  sqlite: {
    id: "sqlite",
    label: "SQLite",
    shortLabel: "SQLite",
    color: "#38bdf8",
    softBg: "rgba(56, 189, 248, 0.16)",
  },
  redis: {
    id: "redis",
    label: "Redis",
    shortLabel: "Redis",
    color: "#f43f5e",
    softBg: "rgba(244, 63, 94, 0.16)",
  },
  clickhouse: {
    id: "clickhouse",
    label: "ClickHouse",
    shortLabel: "CH",
    color: "#f59e0b",
    softBg: "rgba(245, 158, 11, 0.16)",
  },
  mssql: {
    id: "mssql",
    label: "SQL Server",
    shortLabel: "MSSQL",
    color: "#ef4444",
    softBg: "rgba(239, 68, 68, 0.16)",
  },
  mongodb: {
    id: "mongodb",
    label: "MongoDB",
    shortLabel: "Mongo",
    color: "#10b981",
    softBg: "rgba(16, 185, 129, 0.16)",
  },
};

export const DB_ENGINE_LIST: EngineMeta[] = [
  DB_ENGINE_META.mysql,
  DB_ENGINE_META.mariadb,
  DB_ENGINE_META.postgres,
  DB_ENGINE_META.sqlite,
  DB_ENGINE_META.redis,
  DB_ENGINE_META.clickhouse,
  DB_ENGINE_META.mssql,
  DB_ENGINE_META.mongodb,
];

export function getEngineMeta(dbType: string): EngineMeta {
  switch (dbType) {
    case "mariadb":
      return DB_ENGINE_META.mariadb;
    case "postgres":
      return DB_ENGINE_META.postgres;
    case "sqlite":
      return DB_ENGINE_META.sqlite;
    case "redis":
      return DB_ENGINE_META.redis;
    case "clickhouse":
      return DB_ENGINE_META.clickhouse;
    case "mssql":
      return DB_ENGINE_META.mssql;
    case "mongodb":
      return DB_ENGINE_META.mongodb;
    default:
      return DB_ENGINE_META.mysql;
  }
}

interface DbEngineIconProps {
  dbType: string;
  size?: number;
  className?: string;
}

export function DbEngineIcon({ dbType, size = 16, className }: DbEngineIconProps) {
  const key = dbType.toLowerCase();

  if (key === "mariadb") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <path
          d="M4.2 14.5C5.2 9.4 9.1 6.2 13.7 6.2C15.8 6.2 17.6 6.8 18.8 7.8C19.5 8.4 19.7 9.4 19.2 10.2C18.7 11 17.7 11.2 16.8 10.9C15.8 10.6 14.8 11.2 14.3 12.2C13.6 13.6 12.1 14.6 10.2 14.6H4.2Z"
          fill="#c97b63"
        />
        <path
          d="M15.4 6.6L16.8 4.2L17.9 7.1"
          fill="#a95f49"
        />
        <circle cx="16.9" cy="8.7" r="0.9" fill="#0f1117" />
        <path
          d="M3.5 16.6C5.5 15.6 7.5 17.4 9.5 16.6C11.5 15.6 13.5 17.4 15.5 16.6C17.5 15.6 19.3 17.2 20.8 16.5"
          stroke="#e59a82"
          strokeWidth="1.6"
          strokeLinecap="round"
        />
        <path
          d="M4.5 19.4C6.5 18.5 8.5 20.2 10.5 19.4C12.5 18.5 14.5 20.2 16.5 19.4C18 18.8 19.1 19.4 20 19.4"
          stroke="#c97b63"
          strokeWidth="1.5"
          strokeLinecap="round"
          opacity="0.7"
        />
      </svg>
    );
  }

  if (key === "postgres") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <path
          d="M6.8 14.8C4.4 14.8 2.8 12.9 2.8 10.1C2.8 7.2 4.8 4.8 7.8 4.8C8.9 4.8 9.8 5.2 10.5 5.8C11.2 5.2 12.1 4.8 13.2 4.8C16.2 4.8 18.4 7.1 18.4 10.2C18.4 12.8 16.9 14.8 14.5 14.8"
          fill="#336791"
        />
        <path
          d="M7.2 13.4C5.4 13.4 4.2 12 4.2 10C4.2 7.8 5.8 6.1 8 6.1C9.5 6.1 10.7 6.8 11.4 7.9"
          stroke="#93c5fd"
          strokeWidth="1.2"
          strokeLinecap="round"
          opacity="0.65"
        />
        <path
          d="M11.6 8.4C11.6 6.7 13 5.5 14.8 5.5C17.2 5.5 19 7.4 19 10.1C19 12.6 17.6 14.4 15.6 14.9L15.1 17.6C14.8 19.2 13.6 20.1 12.2 19.9C11.1 19.7 10.4 18.8 10.6 17.7C10.7 17.1 11.2 16.7 11.8 16.8C12.3 16.9 12.7 16.6 12.8 16.1L13.1 14.4C12.1 13.7 11.6 12.4 11.6 10.8V8.4Z"
          fill="#4f86f7"
        />
        <circle cx="9.2" cy="9.9" r="0.95" fill="#e6f0ff" />
        <circle cx="15.2" cy="9.9" r="0.95" fill="#e6f0ff" />
        <path
          d="M13.5 14.1L14.2 16.3C14.4 16.8 14.9 16.8 15.1 16.3L15.6 14.6"
          fill="#ffffff"
          opacity="0.9"
        />
      </svg>
    );
  }

  if (key === "sqlite") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <ellipse cx="10.5" cy="6.2" rx="6.5" ry="2.6" fill="#7dd3fc" />
        <path
          d="M4 6.2V11.2C4 12.64 6.91 13.8 10.5 13.8C14.09 13.8 17 12.64 17 11.2V6.2C17 7.64 14.09 8.8 10.5 8.8C6.91 8.8 4 7.64 4 6.2Z"
          fill="#38bdf8"
        />
        <path
          d="M4 11.2V16.4C4 17.84 6.91 19 10.5 19C14.09 19 17 17.84 17 16.4V11.2C17 12.64 14.09 13.8 10.5 13.8C6.91 13.8 4 12.64 4 11.2Z"
          fill="#0284c7"
        />
        <path
          d="M20.2 4.2C17.2 5.4 14.4 8.5 12.5 12.9C11.9 14.3 11.5 15.9 11.2 17.7C11.2 18 11.5 18.2 11.7 18C13.7 16.5 15.8 14.6 17.5 11.9C19.3 9 20.1 6.2 20.2 4.2Z"
          fill="#e0f2fe"
          stroke="#0369a1"
          strokeWidth="0.9"
          strokeLinejoin="round"
        />
        <path d="M12.4 16.8L18.4 6.8" stroke="#0284c7" strokeWidth="1" strokeLinecap="round" />
      </svg>
    );
  }

  if (key === "redis") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <path d="M12 14.6L3.2 18.1L12 21.4L20.8 18.1L12 14.6Z" fill="#9f1239" />
        <path d="M3.2 15.8V18.1L12 21.4V19.1L3.2 15.8Z" fill="#be123c" />
        <path d="M20.8 15.8V18.1L12 21.4V19.1L20.8 15.8Z" fill="#881337" />
        <path d="M12 10.6L3.2 14.1L12 17.4L20.8 14.1L12 10.6Z" fill="#e11d48" />
        <path d="M3.2 11.9V14.1L12 17.4V15.2L3.2 11.9Z" fill="#f43f5e" />
        <path d="M20.8 11.9V14.1L12 17.4V15.2L20.8 11.9Z" fill="#be123c" />
        <path d="M12 4.6L3.2 8.2L12 11.8L20.8 8.2L12 4.6Z" fill="#fb7185" />
        <path d="M12 6.1L13.1 7.6L15 8.1L13.1 8.7L12 10.2L10.9 8.7L9 8.1L10.9 7.6L12 6.1Z" fill="#ffffff" />
      </svg>
    );
  }

  if (key === "clickhouse") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <rect x="2.5" y="4" width="2.8" height="13.5" rx="0.6" fill="#f59e0b" />
        <rect x="2.5" y="17.5" width="2.8" height="2.5" rx="0.4" fill="#ef4444" />
        <rect x="7" y="4" width="2.8" height="16" rx="0.6" fill="#fbbf24" />
        <rect x="11.5" y="4" width="2.8" height="16" rx="0.6" fill="#f59e0b" />
        <rect x="16" y="4" width="2.8" height="16" rx="0.6" fill="#fbbf24" />
        <rect x="20.2" y="9.5" width="2" height="5" rx="0.5" fill="#f59e0b" />
      </svg>
    );
  }

  if (key === "mssql") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <ellipse cx="12" cy="6.5" rx="7.5" ry="3" fill="#ef4444" />
        <path
          d="M4.5 6.5V12C4.5 13.66 7.86 15 12 15C16.14 15 19.5 13.66 19.5 12V6.5"
          fill="#dc2626"
          fillOpacity="0.88"
        />
        <path
          d="M4.5 12V17.5C4.5 19.16 7.86 20.5 12 20.5C16.14 20.5 19.5 19.16 19.5 17.5V12"
          fill="#991b1b"
          fillOpacity="0.92"
        />
        <ellipse cx="12" cy="6.5" rx="7.5" ry="3" stroke="#fca5a5" strokeWidth="1" />
        <path d="M4.5 12C4.5 13.66 7.86 15 12 15C16.14 15 19.5 13.66 19.5 12" stroke="#fca5a5" strokeWidth="1" opacity="0.7" />
      </svg>
    );
  }

  if (key === "mongodb") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        className={className}
        aria-hidden="true"
      >
        <path
          d="M12 2.5C12 2.5 6.8 7.8 6.8 13.3C6.8 16.9 9.1 19.5 11.4 20.2L12 21.8L12.6 20.2C14.9 19.5 17.2 16.9 17.2 13.3C17.2 7.8 12 2.5 12 2.5Z"
          fill="#10b981"
        />
        <path d="M12 4.8V19.9" stroke="#d1fae5" strokeWidth="1.2" strokeLinecap="round" opacity="0.85" />
      </svg>
    );
  }

  // MySQL default
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      className={className}
      aria-hidden="true"
    >
      <path
        d="M19.4 17.2C17.2 16.5 15.8 14.8 15.4 12.1C15 9.1 13.7 6.8 11.2 5.4C9.5 4.4 7.5 4.2 5.8 4.8C5.2 5 5 5.8 5.6 6.1C7.1 6.8 8.1 7.9 8.5 9.3C6.8 9.2 5.1 9.8 3.9 10.9C3.4 11.4 3.8 12.2 4.5 12.1C6.1 11.8 7.6 12.1 8.8 13C9.6 13.6 10.2 14.4 10.7 15.4C11.1 16.2 12 16.5 12.7 16C13.3 15.5 13.4 14.6 13 13.8C12.5 12.9 12.5 11.8 12.9 10.9C13.5 13.8 14.9 16.6 17.9 18.4C18.7 18.9 19.7 18.6 19.8 17.8C19.8 17.5 19.7 17.3 19.4 17.2Z"
        fill="#00758f"
      />
      <path
        d="M10.4 7.1C11.7 7.6 12.6 8.5 13.1 9.7"
        stroke="#38bdf8"
        strokeWidth="1.2"
        strokeLinecap="round"
        opacity="0.7"
      />
      <path
        d="M4.2 17.8C6.6 16.6 8.8 18.5 11.2 17.6"
        stroke="#f29111"
        strokeWidth="1.7"
        strokeLinecap="round"
      />
      <circle cx="15.8" cy="18.2" r="1.45" fill="#f29111" />
    </svg>
  );
}

interface DbEnginePillProps {
  dbType: string;
  compact?: boolean;
  showIcon?: boolean;
}

export function DbEnginePill({ dbType, compact = false, showIcon = false }: DbEnginePillProps) {
  const meta = getEngineMeta(dbType);
  return (
    <span
      className={`inline-flex shrink-0 items-center gap-1 rounded font-mono font-medium leading-none ${
        compact ? "px-1 py-0.5 text-[10px]" : "px-1.5 py-1 text-[11px]"
      }`}
      style={{
        backgroundColor: meta.softBg,
        color: meta.color,
      }}
    >
      {showIcon && <DbEngineIcon dbType={dbType} size={12} />}
      <span>{compact ? meta.shortLabel : meta.label}</span>
    </span>
  );
}
