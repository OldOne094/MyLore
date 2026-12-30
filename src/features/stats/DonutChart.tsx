import { Cell, Pie, PieChart, ResponsiveContainer, Tooltip } from "recharts";
import { ChartBoundary } from "./ChartBoundary";
import { useChartTheme } from "./chartTheme";

/* MISSION-113 — Donut chart for categorical distributions with a text legend
   for accessibility and test visibility. */

const DONUT_COLORS = ["--accent", "--info", "--ok", "--danger", "--text-secondary"];

const donutColor = (index: number) => `var(${DONUT_COLORS[index] ?? "--border-strong"})`;

export function DonutChart({
  data,
  height = 200,
}: {
  data: { key: string; label: string; count: number }[];
  height?: number;
}) {
  const theme = useChartTheme();
  const visible = data.filter((d) => d.count > 0);
  if (visible.length === 0) return null;

  return (
    <ChartBoundary>
      <ResponsiveContainer width="100%" height={height}>
        <PieChart>
          <Tooltip contentStyle={theme.tooltip} />
          <Pie
            data={visible}
            dataKey="count"
            nameKey="label"
            cx="50%"
            cy="50%"
            innerRadius={height * 0.25}
            outerRadius={height * 0.4}
            paddingAngle={2}
            strokeWidth={2}
            stroke="var(--bg-surface)"
          >
            {visible.map((_, index) => (
              <Cell key={`cell-${index}`} fill={donutColor(index)} />
            ))}
          </Pie>
        </PieChart>
      </ResponsiveContainer>
      {/* Accessible text legend */}
      <ul className="mt-2 flex flex-col gap-1">
        {visible.map((row, index) => (
          <li key={row.key} className="flex items-center justify-between gap-2">
            <span className="flex min-w-0 items-center gap-2 text-xs font-medium text-text-secondary">
              <span
                aria-hidden="true"
                className="size-2.5 shrink-0 rounded-full"
                style={{ backgroundColor: donutColor(index) }}
              />
              <span className="truncate">{row.label}</span>
            </span>
            <span className="shrink-0 text-xs font-semibold tabular-nums text-text-primary">
              {row.count}
            </span>
          </li>
        ))}
      </ul>
    </ChartBoundary>
  );
}
