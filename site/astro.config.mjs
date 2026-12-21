import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';

export default defineConfig({
  site: 'https://whosgot.yaasir.dev',
  integrations: [
    starlight({
      title: 'whosgot',
      description: 'See which program has your port, and stop it safely.',
      logo: {
        light: '../assets/logo/whosgot-black.svg',
        dark: '../assets/logo/whosgot-white.svg',
        replacesTitle: true,
      },
      favicon: '/favicon.svg',
      components: {
        Footer: './src/components/Footer.astro',
        Search: './src/components/Search.astro',
        SocialIcons: './src/components/SocialIcons.astro',
        ThemeSelect: './src/components/ThemeToggle.astro',
      },
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/sirrryasir/whosgot' }],
      customCss: ['./src/styles/tokens.css', './src/styles/docs.css'],
      head: [
        { tag: 'meta', attrs: { property: 'og:image', content: 'https://whosgot.yaasir.dev/social-preview.png' } },
        // Links that leave the site open in a new tab.
        { tag: 'script', content: "addEventListener('DOMContentLoaded',()=>{for(const a of document.querySelectorAll('a[href^=\"http\"]'))if(a.host!==location.host){a.target='_blank';a.rel='noopener'}})" },
        { tag: 'link', attrs: { rel: 'preload', href: '/fonts/schibsted.woff2', as: 'font', type: 'font/woff2', crossorigin: true } },
      ],
      expressiveCode: {
        themes: ['vitesse-black', 'vitesse-light'],
        styleOverrides: {
          borderRadius: '10px',
          borderColor: 'var(--line)',
          codeBackground: 'var(--raise)',
          codeFontFamily: 'var(--mono)',
          codeFontSize: '12.5px',
          codePaddingBlock: '0.7rem',
          frames: { shadowColor: 'transparent', terminalBackground: 'var(--raise)', terminalTitlebarBackground: 'var(--raise)', terminalTitlebarBorderBottomColor: 'transparent' },
        },
        defaultProps: { frame: 'none' },
      },
      sidebar: [
        { label: 'Start', items: [{ label: 'Overview', slug: 'docs' }, 'docs/install'] },
        { label: 'Use it', items: ['docs/screen', 'docs/commands', 'docs/stopping', 'docs/filters', 'docs/settings'] },
        { label: 'Automate', items: ['docs/agents', 'docs/scripts'] },
        { label: 'Reference', items: ['docs/systems'] },
      ],
    }),
  ],
});
