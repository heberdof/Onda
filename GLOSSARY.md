# Onda

O tocador de música e vídeo feito para o KoemaOS.

## Language

**Onda**:
O aplicativo que toca música e vídeo guardados no computador. O programa é `koema-onda`. O nome é o mesmo em português, inglês e espanhol (é nome próprio); o que ele é aparece na descrição do lançador ("Tocador de música e vídeo").
_Avoid_: tocador de mídia, player, reprodutor, media player (como nome do aplicativo)

**Modo exclusivo**:
O modo de som em que o Onda fala direto com o aparelho de som, fora da mistura do sistema, e garante que cada amostra chega ao aparelho com o valor que tem no arquivo, na taxa do arquivo, sem volume nem efeito no caminho. Completar com zeros para caber num formato mais largo não altera amostra nenhuma e mantém a garantia. Quando não dá para cumprir, o Onda diz o motivo em vez de converter.
_Avoid_: bit-perfect e hi-fi (como nome do modo), modo audiófilo, modo direto

**Modo compartilhado**:
O modo de som do dia a dia: o som passa pela mistura do sistema, junto dos outros sons do computador.
_Avoid_: modo normal, modo PipeWire

**Sinal**:
O que a barra de controles mostra sobre o caminho do som. "Bit a bit": arquivo sem perdas no modo exclusivo, cada amostra como está no arquivo (com "DSD nativo" ou "DoP" ao lado quando for DSD). "Direto": arquivo com perdas no modo exclusivo; o caminho é o mesmo, mas não há amostras originais a que ser fiel. Apagado: modo compartilhado.

**Fila**:
A lista do que o Onda vai tocar, na ordem.
_Avoid_: lista de reprodução (é a Playlist, guardada), playlist atual

**Biblioteca**:
As músicas que o Onda acha nas pastas da pessoa, e o que ele guarda delas (título, artista, álbum, duração, quando chegou). O Onda nunca muda os arquivos. A música de um disco desligado continua nela, como indisponível; a de um arquivo apagado sai. Um arquivo aberto de fora das pastas toca e não entra nela.
_Avoid_: coleção, acervo, catálogo
