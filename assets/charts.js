// Draws the Usage and Routing charts with Chart.js from what the page already shows.
//
// Each table marked data-chart gets one chart per column listed in data-columns:
// the first cell of each row is the label, and a cell's data-value (or its text)
// is the value. The canvas #series draws usage per day from its data-series JSON,
// grouped and measured as its two selects say.

for (const table of document.querySelectorAll("table[data-chart]")) {
  const rows = [...table.tBodies[0].rows].filter((row) => row.cells.length > 1);
  if (rows.length === 0) continue;
  for (const column of table.dataset.columns.split(" ").map(Number)) {
    const holder = document.createElement("div");
    holder.className = "mb-4 h-48";
    const canvas = document.createElement("canvas");
    canvas.setAttribute("aria-label", table.tHead.rows[0].cells[column].textContent);
    holder.append(canvas);
    table.before(holder);
    const type = table.dataset.chart;
    new Chart(canvas, {
      type,
      data: {
        labels: rows.map((row) => row.cells[0].textContent.trim()),
        datasets: [{
          label: table.tHead.rows[0].cells[column].textContent,
          data: rows.map((row) => Number(row.cells[column].dataset.value ?? row.cells[column].textContent)),
        }],
      },
      options: {
        maintainAspectRatio: false,
        indexAxis: type === "bar" && !("vertical" in table.dataset) ? "y" : "x",
        plugins: { legend: { display: type === "doughnut", position: "right" } },
      },
    });
  }
}

const series = document.getElementById("series");
if (series) {
  const days = JSON.parse(series.dataset.series);
  const measure = document.getElementById("series-measure");
  const by = document.getElementById("series-by");
  let chart;
  const draw = () => {
    const labels = [...new Set(days.map((d) => d.day))];
    const names = [...new Set(days.map((d) => d[by.value]))];
    const datasets = names.map((name) => ({
      label: name,
      data: labels.map((day) =>
        days.filter((d) => d.day === day && d[by.value] === name).reduce((sum, d) => sum + d[measure.value], 0)),
    }));
    chart?.destroy();
    chart = new Chart(series, {
      type: "bar",
      data: { labels, datasets },
      options: { maintainAspectRatio: false, scales: { x: { stacked: true }, y: { stacked: true, beginAtZero: true } } },
    });
  };
  measure.addEventListener("change", draw);
  by.addEventListener("change", draw);
  draw();
}
