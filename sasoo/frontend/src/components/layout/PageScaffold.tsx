import type { ReactNode } from 'react';
import '@/styles/pages-editorial.css';

interface PageScaffoldProps {
  children: ReactNode;
  variant?: 'archive' | 'control' | 'default';
}

export default function PageScaffold({
  children,
  variant = 'default',
}: PageScaffoldProps) {
  const variantClass =
    variant === 'archive'
      ? 'page-scaffold-archive'
      : variant === 'control'
        ? 'page-scaffold-control'
        : 'page-scaffold-default';

  return (
    <div
      data-scaffold-variant={variant}
      className={`page-scaffold scroll-stable ${variantClass}`}
    >
      {children}
    </div>
  );
}
