//! New-document templates.

pub const TEMPLATES: &[(&str, &str)] = &[
    ("Artikel (NL)", ARTICLE_NL),
    ("Article (EN)", ARTICLE_EN),
    ("Artikel met bibliografie (biblatex + Biber)", ARTICLE_BIB),
    ("Verslag / report", REPORT),
    ("Beamer-presentatie", BEAMER),
    ("Leeg", "\\documentclass{article}\n\n\\begin{document}\n\n\\end{document}\n"),
];

const ARTICLE_NL: &str = r"\documentclass[11pt,a4paper]{article}
\usepackage[utf8]{inputenc}
\usepackage[T1]{fontenc}
\usepackage[dutch]{babel}
\usepackage{lmodern}
\usepackage{amsmath, amssymb}
\usepackage{graphicx}
\usepackage[margin=2.5cm]{geometry}
\usepackage{hyperref}

\title{Titel}
\author{Naam}
\date{\today}

\begin{document}
\maketitle

\section{Inleiding}
Hier begint je tekst.

\end{document}
";

const ARTICLE_EN: &str = r"\documentclass[11pt,a4paper]{article}
\usepackage[utf8]{inputenc}
\usepackage[T1]{fontenc}
\usepackage[english]{babel}
\usepackage{lmodern}
\usepackage{amsmath, amssymb}
\usepackage{graphicx}
\usepackage[margin=2.5cm]{geometry}
\usepackage{hyperref}

\title{Title}
\author{Name}
\date{\today}

\begin{document}
\maketitle

\section{Introduction}
Start writing here.

\end{document}
";

const ARTICLE_BIB: &str = r"\documentclass[11pt,a4paper]{article}
\usepackage[utf8]{inputenc}
\usepackage[T1]{fontenc}
\usepackage[dutch]{babel}
\usepackage{csquotes}
\usepackage{lmodern}
\usepackage[margin=2.5cm]{geometry}
% Bibliografie met biblatex. Folio draait Biber automatisch.
% style=authoryear geeft (Auteur, jaar); andere opties: numeric, apa (pakket biblatex-apa).
\usepackage[backend=biber, style=authoryear]{biblatex}
\addbibresource{bronnen.bib}   % maak dit bestand via Bestand -> Nieuw .bib-bestand
\usepackage{hyperref}

\title{Titel}
\author{Naam}
\date{\today}

\begin{document}
\maketitle

\section{Inleiding}
Zoals \textcite{voorbeeld2024} beschrijft \dots{} Of tussen haakjes \parencite{voorbeeld2024}.

\printbibliography[title={Bronnen}]

\end{document}
";

pub const NEW_BIB: &str = r"% Bronnenbestand. Typ @ voor een nieuw item (artikel, boek, website, ...).
% Citeer in je .tex-bestand met \cite{sleutel}, \parencite{sleutel} of \textcite{sleutel}.

@book{voorbeeld2024,
  author    = {Achternaam, Voornaam},
  title     = {Titel van het boek},
  publisher = {Uitgever},
  year      = {2024},
}
";

const REPORT: &str = r"\documentclass[11pt,a4paper]{report}
\usepackage[utf8]{inputenc}
\usepackage[T1]{fontenc}
\usepackage[dutch]{babel}
\usepackage{lmodern}
\usepackage{amsmath, amssymb}
\usepackage{graphicx}
\usepackage{booktabs}
\usepackage[margin=2.5cm]{geometry}
\usepackage{hyperref}

\title{Verslag}
\author{Naam}
\date{\today}

\begin{document}
\maketitle
\tableofcontents

\chapter{Inleiding}

\chapter{Methode}

\chapter{Resultaten}

\chapter{Conclusie}

\end{document}
";

const BEAMER: &str = r"\documentclass{beamer}
\usetheme{metropolis}
\usepackage[dutch]{babel}

\title{Presentatie}
\author{Naam}
\date{\today}

\begin{document}

\begin{frame}
  \titlepage
\end{frame}

\begin{frame}{Eerste slide}
  \begin{itemize}
    \item Punt een
    \item Punt twee
  \end{itemize}
\end{frame}

\end{document}
";
