const root = document.getElementById('root');
const report = error => {
  const msg = document.createElement('pre');
  msg.setAttribute('role', 'alert');
  msg.textContent = error?.message || String(error);
  root.replaceChildren(msg);
};
try {
  const mod = await import('pi-prototype-main');
  const App = mod.default || mod.App || mod.Component || Object.values(mod).find(x => typeof x === 'function');
  if (!App) throw Error('React prototype must export a component');
  class Boundary extends React.Component {
    static getDerivedStateFromError(error) { return {error}; }
    render() {
      return this.state?.error ? React.createElement('pre', {role:'alert'}, this.state.error.message) : this.props.children;
    }
  }
  window.canvasPackages['react-dom/client'].createRoot(root).render(React.createElement(Boundary, null, React.createElement(App)));
} catch (error) { report(error); }
