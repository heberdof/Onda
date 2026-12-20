# 0001: O GStreamer decodifica; no modo exclusivo, quem escreve no aparelho é o Onda

Data: 2026-12-18
Status: aceita

## Contexto

O Onda toca música e vídeo. No modo exclusivo ele promete que cada amostra chega ao aparelho de som com o valor que tem no arquivo, mostra essa garantia na tela e, quando não consegue cumprir, diz o motivo em vez de converter. No modo compartilhado o som passa pela mistura do sistema, e ali cabem equalizador, ReplayGain e transição entre faixas. O vídeo precisa de decodificação pela placa, legendas, várias faixas de som e som casado com a imagem.

Antes de escolher, medimos (GStreamer 1.28.9, com um aparelho do ALSA que grava em arquivo o que recebe):

- Um caminho do GStreamer montado à mão, sem conversor, entrega o conteúdo de uma faixa sem perdas idêntico byte a byte (FLAC de 16 bits a 44,1 kHz, de 24 bits a 96 e a 192 kHz; WAV de 16 bits a 44,1 kHz e de 32 bits a 384 kHz), e falha em vez de converter quando o formato não casa.
- Mas a saída de som dele para o ALSA perde ou insere amostras: o primeiro quadro no começo da faixa; um quadro na emenda de duas faixas; 60 ms do fim de uma faixa e 7,3 ms do começo da seguinte quando a taxa muda. Nenhum ajuste dela a faz escrever tudo o que recebe.
- O mesmo som, decodificado por ele e gravado direto em arquivo, sai exato nos três casos. A perda está só na peça que escreve no aparelho.

## Decisão

Decidido pelo mantenedor em 2026-12-18:

- O GStreamer lê e decodifica tudo, música e vídeo.
- O vídeo toca inteiro no GStreamer, som incluído.
- A música no modo compartilhado toca no GStreamer, com os efeitos que só existem nesse modo.
- A música no modo exclusivo é só decodificada pelo GStreamer; quem escreve no aparelho é código do Onda, direto no ALSA, sem nenhuma etapa que possa alterar as amostras. São do Onda também: o pedido do aparelho ao servidor de som e a devolução dele, o empacotamento do DSD em PCM (DoP), o leitor de arquivos `.dff` e o volume pelo controle do próprio aparelho.
- A exatidão do modo exclusivo é provada por teste, sem som de verdade: um aparelho do ALSA que grava em arquivo recebe o que o Onda escreve, e o teste compara o **valor de cada amostra** com o do arquivo de origem (a arrumação dos bits pode ser outra: 24 bits em 3 bytes, em 32, ou 32 com zeros embaixo), também na emenda de duas faixas e na troca de taxa. Num arquivo com perdas a comparação é com o que o decodificador entregou, e o sinal na tela é "Direto", não "Bit a bit".

## Alternativas

| Alternativa | Por que não |
|---|---|
| O GStreamer para tudo, também a escrita no modo exclusivo | A saída de som dele encaixa as amostras pelo relógio e descarta ou completa com silêncio o que não cabe: quebra a promessa na emenda e no começo, e não há ajuste que resolva (medido). |
| Música toda nossa, com decodificadores em Rust | Muito mais código, e faltam formatos na biblioteca disponível; dois motores inteiros no mesmo programa. |
| A libmpv | O manual dela diz que o modo exclusivo não vale para o ALSA e que, sem intervalo entre faixas, as seguintes são reamostradas para a taxa da primeira; o vídeo no GTK 4 passaria por uma textura, sem a entrega direta da placa. |
| As bibliotecas do FFmpeg com tudo nosso | Controle total, e tudo por fazer: sincronismo, legendas, faixas, velocidade, miniaturas. |

## Consequências

- O laço de escrita no aparelho é nosso: períodos, falta de dados, pausa, esvaziar no fim, aparelho que some, e a posição da música calculada por nós.
- Dependências: as bibliotecas do GStreamer para Rust, a peça dele que entrega vídeo ao GTK 4 (ligada dentro do programa) e a biblioteca do ALSA; no sistema, os pacotes do GStreamer.
- Dois caminhos de música (um por modo) têm de se comportar igual no que a pessoa vê: fila, posição, pausa, faixas sem intervalo.
- Se o GStreamer ganhar uma saída que escreva todas as amostras, dá para trocar só a última etapa.
- Não provado quando a decisão foi tomada: o laço de escrita (ainda não existia), o comportamento num aparelho de verdade (o da prova não tem relógio e aceita qualquer formato), o sincronismo fino do vídeo sem o compositor informar o instante de cada quadro.
