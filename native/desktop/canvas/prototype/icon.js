function icon(name, nodes) {
  return React.forwardRef(({size = 20, strokeWidth = 2, color = 'currentColor', children, ...props}, ref) =>
    React.createElement('svg', {ref, width: size, height: size, viewBox: '0 0 24 24',
      fill: 'none', stroke: color, strokeWidth, strokeLinecap: 'round', strokeLinejoin: 'round',
      'data-lucide': name, ...props},
      ...nodes.map(([tag, attrs]) => React.createElement(tag, attrs)), children));
}
